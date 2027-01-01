//! Desktop and phone notices built from local caches.
//! Rule notices (PR/MR, tickets, meetings, chat mentions & DMs) run every
//! minute even when the assistant is off. Mail has no rule notice: it notifies
//! only when the optional model check ranks an item as urgent ("now").

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use time::{Duration, OffsetDateTime};

use super::engine;
use super::items;
use super::store;
use super::trace;
use super::triage;
use crate::commands::AppState;
use crate::db::{
    self, code_host as ch, google as gdb, google_chat as gcdb, issues as issues_db,
    jira as jira_db, slack as sdb, teams as tdb,
};
use crate::google::calendar;
use crate::modules::{Capability, ModuleId};

pub const SEEN_KEY: &str = "assistant_notices_seen";
pub const LAST_CHECK_KEY: &str = "assistant_last_model_check";
const RETENTION_SECS: i64 = 30 * 86_400;
const MAX_SEEN: usize = 2_000;
const MEETING_LEAD_MINS: i64 = 10;
const MAX_INDIVIDUAL: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    source: &'static str,
    key: String,
    group: Option<String>,
    title: String,
    body: String,
}

/// Both checks read, change and save the seen keys; one at a time.
static SEEN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeenStore {
    #[serde(default)]
    initialized_sources: BTreeSet<String>,
    #[serde(default)]
    entries: BTreeMap<String, i64>,
}

impl SeenStore {
    /// Forget old keys, but never one that is `current`: it would be shown again.
    fn prune(&mut self, now_secs: i64, current: &BTreeSet<String>) {
        let cutoff = now_secs - RETENTION_SECS;
        self.entries
            .retain(|k, ts| *ts >= cutoff || current.contains(k));
        if self.entries.len() > MAX_SEEN {
            let mut by_age: Vec<(String, i64)> = self
                .entries
                .iter()
                .filter(|(k, _)| !current.contains(*k))
                .map(|(k, v)| (k.clone(), *v))
                .collect();
            by_age.sort_by_key(|(k, ts)| (*ts, k.clone()));
            let drop_count = self.entries.len() - MAX_SEEN;
            for (k, _) in by_age.into_iter().take(drop_count) {
                self.entries.remove(&k);
            }
        }
    }
}

async fn load_seen(pool: &SqlitePool) -> SeenStore {
    let Ok(Some(raw)) = db::load_setting(pool, SEEN_KEY).await else {
        return SeenStore::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

async fn save_seen(pool: &SqlitePool, seen: &SeenStore) -> Result<(), String> {
    let json = serde_json::to_string(seen).map_err(|_| "Internal error.".to_string())?;
    db::save_setting(pool, SEEN_KEY, &json)
        .await
        .map_err(|_| "Internal error.".to_string())
}

fn summarize(fresh: &[Notice]) -> Vec<Notice> {
    if fresh.is_empty() {
        return Vec::new();
    }
    if fresh.len() <= MAX_INDIVIDUAL {
        return fresh.to_vec();
    }
    let titles: Vec<&str> = fresh
        .iter()
        .take(MAX_INDIVIDUAL)
        .map(|n| n.title.as_str())
        .collect();
    vec![Notice {
        title: format!("{} things need you", fresh.len()),
        body: Some(titles.join(", ")),
        url: None,
    }]
}

/// Apply `seen` to `candidates` (per source initialization, stable keys, group dedup).
/// Mentions appear after DMs in `candidates` so a mention supersedes a DM in the same group.
fn select_new_notices(
    seen: &mut SeenStore,
    active_sources: &[&'static str],
    candidates: Vec<Candidate>,
    now_secs: i64,
) -> Vec<Notice> {
    let mut newly_initialized: BTreeSet<&'static str> = BTreeSet::new();
    for &src in active_sources {
        if seen.initialized_sources.insert(src.to_string()) {
            newly_initialized.insert(src);
        }
    }

    let current: BTreeSet<String> = candidates.iter().map(|c| c.key.clone()).collect();
    let mut fresh_by_key: Vec<(Option<String>, Notice)> = Vec::new();
    for c in candidates {
        if newly_initialized.contains(c.source) {
            seen.entries.insert(c.key, now_secs);
            continue;
        }
        if seen.entries.contains_key(&c.key) {
            continue;
        }
        seen.entries.insert(c.key, now_secs);
        fresh_by_key.push((
            c.group,
            Notice {
                title: c.title,
                body: Some(c.body),
                url: None,
            },
        ));
    }

    // Group deduplication: keep the last entry per group (mentions come after DMs).
    let mut dedup: Vec<Notice> = Vec::new();
    let mut group_idx: BTreeMap<String, usize> = BTreeMap::new();
    for (group, notice) in fresh_by_key {
        if let Some(g) = group {
            if let Some(&idx) = group_idx.get(&g) {
                dedup[idx] = notice;
                continue;
            }
            group_idx.insert(g, dedup.len());
        }
        dedup.push(notice);
    }

    seen.prune(now_secs, &current);
    summarize(&dedup)
}

fn pr_candidates(source: &'static str, kind: &str, prs: &[ch::PrRow]) -> Vec<Candidate> {
    let mut out = Vec::new();
    for pr in prs {
        let body = format!(
            "{} ({})",
            pr.title.as_deref().unwrap_or("Untitled"),
            pr.repo
        );
        if pr.bucket == "needs_review" {
            out.push(Candidate {
                source,
                key: format!("review:{source}:{}", pr.id),
                group: None,
                title: format!("{kind} to review"),
                body: body.clone(),
            });
        }
        if pr.bucket == "mine" && pr.review_decision.as_deref() == Some("changes_requested") {
            out.push(Candidate {
                source,
                key: format!("changes:{source}:{}", pr.id),
                group: None,
                title: format!("Changes requested on your {kind}"),
                body: body.clone(),
            });
        }
        if pr.bucket == "mine" && pr.ci_status.as_deref() == Some("failure") {
            out.push(Candidate {
                source,
                key: format!("ci:{source}:{}", pr.id),
                group: None,
                title: format!("Pipeline failed on your {kind}"),
                body,
            });
        }
    }
    out
}

async fn collect_rule_candidates(
    state: &AppState,
    now: OffsetDateTime,
) -> Result<(Vec<&'static str>, Vec<Candidate>), String> {
    let pool = &state.pool;
    let db_err = |_| "Internal error.".to_string();
    let include_tracker = state.capability(Capability::Tracker);
    let mut active_sources: Vec<&'static str> = Vec::new();
    let mut out: Vec<Candidate> = Vec::new();

    // PRs / MRs
    for (module, source, kind, tables) in [
        (ModuleId::Github, "github", "PR", ch::GITHUB),
        (ModuleId::Gitlab, "gitlab", "MR", ch::GITLAB),
        (ModuleId::Bitbucket, "bitbucket", "PR", ch::BITBUCKET),
    ] {
        if !state.module_active(module) {
            continue;
        }
        active_sources.push(source);
        let rows = ch::list_rows(pool, tables, include_tracker)
            .await
            .map_err(db_err)?;
        out.extend(pr_candidates(source, kind, &rows));
    }

    // Assigned tickets (Linear & Jira only, same as useAlerts).
    if state.module_active(ModuleId::Linear) {
        if let Some((viewer_id, _)) = db::load_me(pool).await.map_err(db_err)? {
            active_sources.push("linear-tickets");
            for row in issues_db::load_issues(pool, None, Some(viewer_id), None)
                .await
                .map_err(db_err)?
            {
                let i = row.issue;
                if matches!(i.state_type.as_str(), "completed" | "canceled") {
                    continue;
                }
                out.push(Candidate {
                    source: "linear-tickets",
                    key: format!("ticket:{}", i.id),
                    group: None,
                    title: format!("Assigned to you: {}", i.identifier),
                    body: i.title,
                });
            }
        }
    }
    if state.module_active(ModuleId::Jira) {
        if let Some((viewer_id, _)) = jira_db::load_viewer(pool).await.map_err(db_err)? {
            active_sources.push("jira-tickets");
            let filters = jira_db::Filters {
                assignee_id: Some(viewer_id),
                ..Default::default()
            };
            for row in jira_db::list_tasks(pool, &filters).await.map_err(db_err)? {
                let i = row.issue;
                if matches!(i.state_type.as_str(), "completed" | "canceled") {
                    continue;
                }
                out.push(Candidate {
                    source: "jira-tickets",
                    key: format!("ticket:{}", i.id),
                    group: None,
                    title: format!("Assigned to you: {}", i.identifier),
                    body: i.title,
                });
            }
        }
    }

    // Meetings starting within 10 minutes.
    if state.module_active(ModuleId::GoogleCalendar)
        && !gdb::accounts_for_service(pool, ModuleId::GoogleCalendar)
            .await
            .map_err(db_err)?
            .is_empty()
    {
        active_sources.push("meetings");
        let today = calendar::dhaka_day(now);
        let day_after = calendar::dhaka_day(now + Duration::days(2));
        for e in gdb::list_events(pool, &today, &day_after)
            .await
            .map_err(db_err)?
        {
            if e.all_day {
                continue;
            }
            let Some(start) = calendar::parse_instant(&e.start_at) else {
                continue;
            };
            let wait = start - now;
            if wait >= Duration::ZERO && wait <= Duration::minutes(MEETING_LEAD_MINS) {
                out.push(Candidate {
                    source: "meetings",
                    key: format!(
                        "meeting:{}:{}:{}:{}",
                        e.account_id, e.calendar_id, e.id, e.start_at
                    ),
                    group: None,
                    title: "Meeting soon".to_string(),
                    body: e.title,
                });
            }
        }
    }

    // Chat: Google Chat, Slack, Teams (DMs first, then mentions so mentions win per group).
    if state.module_active(ModuleId::GoogleChat)
        && !gdb::accounts_for_service(pool, ModuleId::GoogleChat)
            .await
            .map_err(db_err)?
            .is_empty()
    {
        active_sources.push("google-chat");
        for c in gcdb::list_conversations(pool).await.map_err(db_err)? {
            if c.kind == "channel" || c.unread_count <= 0 {
                continue;
            }
            let latest = c.latest_ts.unwrap_or_default();
            out.push(Candidate {
                source: "google-chat",
                key: format!("google-chat:dm:{}:{latest}", c.id),
                group: Some(format!("google-chat:{}", c.id)),
                title: c.name.unwrap_or_else(|| "Direct message".to_string()),
                body: c
                    .latest_snippet
                    .unwrap_or_else(|| "New message".to_string()),
            });
        }
        for m in gcdb::list_mentions(pool).await.map_err(db_err)? {
            let text = m
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Open Google Chat to read it");
            out.push(Candidate {
                source: "google-chat",
                key: format!("google-chat:mention:{}:{}", m.conversation_id, m.ts),
                group: Some(format!("google-chat:{}", m.conversation_id)),
                title: format!(
                    "{} mentioned you",
                    m.user_name.unwrap_or_else(|| "Someone".to_string())
                ),
                body: text.to_string(),
            });
        }
    }

    if state.module_active(ModuleId::Slack)
        && sdb::load_slack_identity(pool)
            .await
            .map_err(db_err)?
            .is_some()
    {
        active_sources.push("slack");
        for c in sdb::list_conversations(pool).await.map_err(db_err)? {
            if c.kind == "channel" || c.unread_count <= 0 {
                continue;
            }
            let latest = c.latest_ts.unwrap_or_default();
            out.push(Candidate {
                source: "slack",
                key: format!("slack:dm:{}:{latest}", c.id),
                group: Some(format!("slack:{}", c.id)),
                title: c.name.unwrap_or_else(|| "Direct message".to_string()),
                body: c
                    .latest_snippet
                    .unwrap_or_else(|| "New message".to_string()),
            });
        }
        for m in sdb::list_mentions(pool, include_tracker)
            .await
            .map_err(db_err)?
        {
            let text = m
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Open Slack to read it");
            out.push(Candidate {
                source: "slack",
                key: format!("slack:mention:{}:{}", m.conversation_id, m.ts),
                group: Some(format!("slack:{}", m.conversation_id)),
                title: format!(
                    "{} mentioned you",
                    m.user_name.unwrap_or_else(|| "Someone".to_string())
                ),
                body: text.to_string(),
            });
        }
    }

    if state.module_active(ModuleId::Teams)
        && tdb::load_identity(pool).await.map_err(db_err)?.is_some()
    {
        active_sources.push("teams");
        for c in tdb::list_conversations(pool).await.map_err(db_err)? {
            if c.kind == "channel" || c.unread_count <= 0 {
                continue;
            }
            let latest = c.latest_ts.unwrap_or_default();
            out.push(Candidate {
                source: "teams",
                key: format!("teams:dm:{}:{latest}", c.id),
                group: Some(format!("teams:{}", c.id)),
                title: c.name.unwrap_or_else(|| "Direct message".to_string()),
                body: c
                    .latest_snippet
                    .unwrap_or_else(|| "New message".to_string()),
            });
        }
        for m in tdb::list_mentions(pool, include_tracker)
            .await
            .map_err(db_err)?
        {
            let text = m
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Open Teams to read it");
            out.push(Candidate {
                source: "teams",
                key: format!("teams:mention:{}:{}", m.conversation_id, m.ts),
                group: Some(format!("teams:{}", m.conversation_id)),
                title: format!(
                    "{} mentioned you",
                    m.user_name.unwrap_or_else(|| "Someone".to_string())
                ),
                body: text.to_string(),
            });
        }
    }

    Ok((active_sources, out))
}

/// Evaluate rule-based notices and persist seen keys. Runs even when the assistant is off.
pub async fn check_rules(state: &AppState, now: OffsetDateTime) -> Vec<Notice> {
    let Ok((active_sources, candidates)) = collect_rule_candidates(state, now).await else {
        return Vec::new();
    };
    let _one = SEEN_LOCK.lock().await;
    let before = load_seen(&state.pool).await;
    let mut seen = before.clone();
    let now_secs = now.unix_timestamp();
    let notices = select_new_notices(&mut seen, &active_sources, candidates, now_secs);
    // Not remembered means it would be shown again every minute, so show nothing.
    if seen != before && save_seen(&state.pool, &seen).await.is_err() {
        return Vec::new();
    }
    notices
}

/// Optionally triage new unranked mail and chat items with the model (`replace = false`),
/// returning notices for items ranked `"urgent"` (mapped to the prompt's `"now"`) not yet notified.
/// Skips silently when off, not due, busy, server down, or another model is loaded.
pub async fn check_with_model(state: &AppState, now: OffsetDateTime) -> Vec<Notice> {
    if !state.module_active(ModuleId::Llm) {
        return Vec::new();
    }
    let Ok(settings) = engine::load_settings(&state.pool).await else {
        return Vec::new();
    };
    if !settings.enabled || !matches!(settings.check_minutes, 15 | 30 | 60) {
        return Vec::new();
    }
    let now_secs = now.unix_timestamp();
    let last_secs = db::load_setting(&state.pool, LAST_CHECK_KEY)
        .await
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse::<i64>().ok());
    if let Some(last) = last_secs {
        if now_secs - last < i64::from(settings.check_minutes) * 60 {
            return Vec::new();
        }
    }

    let Ok(all_items) = items::collect(state, now).await else {
        return Vec::new();
    };
    let mail_chat: Vec<items::Item> = all_items
        .into_iter()
        .filter(|i| matches!(i.source, "mail" | "chat"))
        .collect();
    if mail_chat.is_empty() {
        let _ = db::save_setting(&state.pool, LAST_CHECK_KEY, &now_secs.to_string()).await;
        return Vec::new();
    }

    let Ok(done) = store::load_triage(&state.pool).await else {
        return Vec::new();
    };
    if triage::pending(&mail_chat, &done).is_empty() {
        let _ = db::save_setting(&state.pool, LAST_CHECK_KEY, &now_secs.to_string()).await;
        return Vec::new();
    }

    let generation = state.assistant.generation.load(Ordering::SeqCst);
    let keep_going = || state.assistant.generation.load(Ordering::SeqCst) == generation;
    let now_str = calendar::format_instant(now);
    let items_ref = &mail_chat;
    let now_ref = &now_str;
    let keep_ref: &(dyn Fn() -> bool + Send + Sync) = &keep_going;

    let run = engine::try_with_model(state, false, keep_ref, |router, model| async move {
        let work = async {
            triage::run_subset(&router, &model, &state.pool, items_ref, now_ref, keep_ref)
                .await
                .map_err(|e| e.to_string())
        };
        // Started here, so a check that finds the model busy leaves no trace.
        let task = "Check new mail and messages.".to_string();
        trace::run("notices-check", None, task, work, |saved| {
            format!("Sorted {saved} items.")
        })
        .await
    })
    .await;

    if run.is_err() || !keep_going() {
        return Vec::new();
    }

    let _ = db::save_setting(&state.pool, LAST_CHECK_KEY, &now_secs.to_string()).await;

    let Ok(triage_rows) = store::load_triage(&state.pool).await else {
        return Vec::new();
    };
    let _one = SEEN_LOCK.lock().await;
    let mut seen = load_seen(&state.pool).await;
    let mut current = BTreeSet::new();
    let mut fresh: Vec<Notice> = Vec::new();
    for item in &mail_chat {
        let Some(row) = triage_rows
            .iter()
            .find(|r| r.item_key == item.key && r.version == item.version)
        else {
            continue;
        };
        if row.priority != "urgent" {
            continue;
        }
        let key = format!("model:{}:{}", item.key, item.version);
        current.insert(key.clone());
        if seen.entries.contains_key(&key) {
            continue;
        }
        seen.entries.insert(key, now_secs);
        fresh.push(Notice {
            title: format!("{}: {}", item.context, item.title),
            body: Some(row.reason.clone()),
            url: None,
        });
    }
    seen.prune(now_secs, &current);
    if save_seen(&state.pool, &seen).await.is_err() {
        return Vec::new();
    }
    summarize(&fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::reports::set_llm_config_logic;
    use crate::commands::test_state;
    use crate::google::calendar::{ParsedCalendar, ParsedEvent};
    use crate::google::gmail::ParsedMail;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn read_line(sock: &mut TcpStream) -> Option<String> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = sock.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..end]);
        head.lines()
            .next()
            .map(|l| l.trim_end_matches('\r').to_string())
    }

    async fn fake_router(
        responses: Vec<(&'static str, serde_json::Value)>,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let log_c = log.clone();
        let q = Arc::new(Mutex::new(VecDeque::from(responses)));
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                if let Some(line) = read_line(&mut sock).await {
                    log_c.lock().unwrap().push(line);
                }
                let (status, payload) = q
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(("500 Internal Server Error", json!({})));
                let body = payload.to_string();
                let resp = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        (format!("http://{addr}"), log)
    }

    fn cand(source: &'static str, key: &str, title: &str) -> Candidate {
        Candidate {
            source,
            key: key.into(),
            group: None,
            title: title.into(),
            body: "body".into(),
        }
    }

    #[test]
    fn first_run_is_silent_only_new_keys_notify_and_above_three_summarizes() {
        let mut seen = SeenStore::default();
        let now = 1_800_000_000;

        // First run records silently.
        let first = select_new_notices(
            &mut seen,
            &["github"],
            vec![cand("github", "k1", "One"), cand("github", "k2", "Two")],
            now,
        );
        assert!(first.is_empty());

        // Same keys stay silent.
        let second = select_new_notices(
            &mut seen,
            &["github"],
            vec![cand("github", "k1", "One"), cand("github", "k2", "Two")],
            now + 60,
        );
        assert!(second.is_empty());

        // Four new keys collapse to one summary with the first three titles.
        let third = select_new_notices(
            &mut seen,
            &["github"],
            vec![
                cand("github", "n1", "A"),
                cand("github", "n2", "B"),
                cand("github", "n3", "C"),
                cand("github", "n4", "D"),
            ],
            now + 120,
        );
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].title, "4 things need you");
        assert_eq!(third[0].body.as_deref(), Some("A, B, C"));
    }

    #[tokio::test]
    async fn chat_rules_cover_google_chat_slack_and_teams_and_meeting_window() {
        let now = calendar::parse_instant("2026-12-30T10:00:00Z").unwrap();
        let (_d, state) = test_state(&[
            ModuleId::GoogleChat,
            ModuleId::Slack,
            ModuleId::Teams,
            ModuleId::GoogleCalendar,
        ])
        .await;
        gdb::upsert_account(&state.pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        gdb::assign_service(&state.pool, "a1", ModuleId::GoogleChat)
            .await
            .unwrap();
        gdb::assign_service(&state.pool, "a1", ModuleId::GoogleCalendar)
            .await
            .unwrap();
        sdb::save_slack_identity(&state.pool, "U1", "T1", "https://acme.slack.com/", None)
            .await
            .unwrap();
        tdb::save_identity(&state.pool, "t-me", Some("Me"))
            .await
            .unwrap();

        // First run silent.
        assert!(check_rules(&state, now).await.is_empty());

        // Add Google Chat DM + mention in same room (mention wins), Slack DM, Teams mention,
        // one meeting in 5 min (notifies), one in 15 min (ignored).
        gcdb::replace_catchup(
            &state.pool,
            "a1",
            &[gcdb::SpaceInsert {
                id: "s1".into(),
                kind: "dm".into(),
                name: Some("Alice".into()),
                unread_count: 1,
                has_mention: true,
                latest_at: Some("2026-12-30T09:59:00Z".into()),
                latest_message_id: Some("gm1".into()),
                latest_snippet: Some("ping".into()),
            }],
            &[],
            &[gcdb::MessageInsert {
                space_id: "s1".into(),
                id: "gm1".into(),
                thread_id: None,
                user_id: Some("u2".into()),
                user_name: Some("Alice".into()),
                text: "hey @me".into(),
                is_mention: true,
                created_at: "2026-12-30T09:59:00Z".into(),
            }],
            Some("u1"),
            "now",
        )
        .await
        .unwrap();

        sdb::replace_catchup(
            &state.pool,
            &[sdb::ConversationInsert {
                id: "D1".into(),
                kind: "dm".into(),
                name: Some("Bob".into()),
                partner_user_id: Some("U2".into()),
                unread_count: 1,
                has_mention: false,
                unread_threads: 0,
                last_read_ts: None,
                latest_ts: Some("100.1".into()),
                latest_snippet: Some("quick question".into()),
            }],
            &[],
            &[],
            "now",
        )
        .await
        .unwrap();

        tdb::replace_catchup(
            &state.pool,
            &[],
            &[tdb::MessageInsert {
                chat_id: "tc1".into(),
                id: "tm1".into(),
                user_id: Some("u3".into()),
                user_name: Some("Cara".into()),
                text: Some("look here".into()),
                is_mention: true,
                linear_identifier: None,
                created_at: "2026-12-30T09:59:00Z".into(),
            }],
            "now",
        )
        .await
        .unwrap();

        gdb::upsert_calendars(
            &state.pool,
            "a1",
            &[ParsedCalendar {
                id: "primary".into(),
                name: "Primary".into(),
                color: None,
                primary: true,
                access_role: Some("owner".into()),
            }],
        )
        .await
        .unwrap();
        gdb::set_selected(&state.pool, "a1", &["primary".into()])
            .await
            .unwrap();
        gdb::replace_events(
            &state.pool,
            "a1",
            "primary",
            &[
                ParsedEvent {
                    id: "soon".into(),
                    title: "Standup".into(),
                    description: None,
                    location: None,
                    html_link: None,
                    meet_link: None,
                    all_day: false,
                    start_at: "2026-12-30T10:05:00Z".into(),
                    end_at: "2026-12-30T10:30:00Z".into(),
                    start_day: "2026-12-30".into(),
                    end_day: "2026-12-30".into(),
                    attendee_count: 2,
                },
                ParsedEvent {
                    id: "later".into(),
                    title: "Later sync".into(),
                    description: None,
                    location: None,
                    html_link: None,
                    meet_link: None,
                    all_day: false,
                    start_at: "2026-12-30T10:15:00Z".into(),
                    end_at: "2026-12-30T10:45:00Z".into(),
                    start_day: "2026-12-30".into(),
                    end_day: "2026-12-30".into(),
                    attendee_count: 2,
                },
            ],
            None,
            "now",
        )
        .await
        .unwrap();

        let got = check_rules(&state, now).await;
        // 4 items (meeting soon, gchat mention winning over DM, slack DM, teams mention) -> summary!
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].title, "4 things need you");
        let body = got[0].body.as_deref().unwrap();
        assert!(body.contains("Meeting soon"), "{body}");
        assert!(body.contains("Alice mentioned you"), "{body}");
        assert!(body.contains("Bob"), "{body}");
    }

    #[tokio::test]
    async fn model_check_skips_silently_when_another_model_is_loaded() {
        let now = calendar::parse_instant("2026-12-30T10:00:00Z").unwrap();
        let (url, log) = fake_router(vec![(
            "200 OK",
            json!({ "data": [{ "id": "other-model", "status": { "value": "loaded" } }] }),
        )])
        .await;
        let (_d, state) = test_state(&[ModuleId::Llm, ModuleId::Gmail]).await;
        engine::save_settings(
            &state.pool,
            &engine::Settings {
                enabled: true,
                check_minutes: 15,
                ..engine::Settings::default()
            },
        )
        .await
        .unwrap();
        set_llm_config_logic(
            state.secret_store.clone(),
            &state.pool,
            url,
            "ours".to_string(),
            None,
        )
        .await
        .unwrap();
        gdb::upsert_account(&state.pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        crate::db::gmail::replace_all(
            &state.pool,
            "a1",
            &[ParsedMail {
                id: "m1".into(),
                thread_id: "t1".into(),
                from_name: Some("Boss".into()),
                from_addr: Some("boss@x.example".into()),
                subject: "Urgent".into(),
                snippet: "need now".into(),
                date_ms: (now.unix_timestamp_nanos() / 1_000_000) as i64,
                category: "primary".into(),
                important: true,
                unread: true,
                in_inbox: true,
                ..Default::default()
            }],
            Some("1"),
            "now",
        )
        .await
        .unwrap();

        let got = check_with_model(&state, now).await;
        assert!(got.is_empty());
        let recorded = log.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0], "GET /models HTTP/1.1");
    }

    #[test]
    fn something_still_open_is_not_shown_again_after_thirty_days() {
        let open = || {
            vec![Candidate {
                source: "s",
                key: "ticket:1".into(),
                group: None,
                title: "Assigned to you".into(),
                body: "x".into(),
            }]
        };
        let mut seen = SeenStore::default();
        seen.initialized_sources.insert("s".into());
        assert_eq!(select_new_notices(&mut seen, &["s"], open(), 0).len(), 1);
        for day in [31, 32, 90] {
            assert!(select_new_notices(&mut seen, &["s"], open(), day * 86_400).is_empty());
        }
    }
}
