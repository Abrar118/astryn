//! Read-only tools over the work caches: Jira tickets, merge requests with
//! their pipelines, chats (Google Chat, Slack, Teams), and Linear inbox
//! notifications. They answer with a picked set of fields, so a list stays
//! short and a new cache column is never exposed by accident.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

use super::tools::{out, parse, R};
use crate::commands::{self, google_chat, AppState};
use crate::db::code_host::PrRow;
use crate::db::{google as gdb, google_chat as gcdb, jira as jdb, slack as sdb, teams as tdb};
use crate::linear::issues::ParsedNotification;
use crate::modules::{Capability, ModuleId};

/// Rows per list, newest first.
const MAX_ROWS: usize = 100;
const MAX_CHAT_ROWS: usize = 50;
const MAX_CHAT_SNIPPET_CHARS: usize = 300;
const MAX_CHAT_MESSAGES: usize = 40;
const MAX_CHAT_MESSAGE_CHARS: usize = 1_000;
const MAX_LINEAR_NOTIFICATIONS: usize = 50;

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

type HostRow = (&'static str, PrRow);

/// Every cached pull request of the code hosts that are on.
async fn pull_requests(app: &AppHandle, state: &AppState) -> Result<Vec<HostRow>, String> {
    let mut rows: Vec<HostRow> = Vec::new();
    let mut add = |host, dashboard: commands::github::PrDashboard| {
        rows.extend(dashboard.prs.into_iter().map(|pr| (host, pr)))
    };
    let err = |e: commands::CmdError| e.to_string();
    if state.module_active(ModuleId::Gitlab) {
        let list = commands::gitlab::list_gitlab_mrs(app.state()).await;
        add("gitlab", list.map_err(err)?);
    }
    if state.module_active(ModuleId::Github) {
        let list = commands::github::list_github_prs(app.state()).await;
        add("github", list.map_err(err)?);
    }
    if state.module_active(ModuleId::Bitbucket) {
        let list = commands::bitbucket::list_bitbucket_prs(app.state()).await;
        add("bitbucket", list.map_err(err)?);
    }
    // Merged is final, so it wins over a row another scope still holds as open.
    rows.sort_by_key(|(_, pr)| pr.bucket != "merged");
    Ok(rows)
}

/// The rows `wanted` accepts, once each, newest first.
fn merge_requests<'a>(rows: &'a [HostRow], wanted: impl Fn(&PrRow) -> bool) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut found: Vec<&'a HostRow> = rows
        .iter()
        .filter(|(host, pr)| wanted(pr) && seen.insert((*host, pr.id.as_str())))
        .collect();
    found.sort_by(|a, b| b.1.updated_at.cmp(&a.1.updated_at));
    found
        .into_iter()
        .take(MAX_ROWS)
        .map(|(host, pr)| {
            let mut row = pick(
                pr,
                &[
                    "repo",
                    "number",
                    "title",
                    "branch",
                    "baseBranch",
                    "reviewDecision",
                    "mergeable",
                    "authorLogin",
                    "url",
                    "updatedAt",
                    "mergedAt",
                ],
            );
            let status = match (pr.bucket.as_str(), pr.draft) {
                ("merged", _) => "merged",
                (_, true) => "draft",
                _ => "open",
            };
            row.insert("provider".into(), json!(host));
            row.insert("status".into(), json!(status));
            // Merged ones are listed without their pipeline.
            if status != "merged" {
                row.insert("pipeline".into(), json!(pr.ci_status));
            }
            let tickets: Vec<&str> = pr
                .jira_issues
                .iter()
                .map(|t| t.identifier.as_str())
                .collect();
            row.insert("tickets".into(), json!(tickets));
            Value::Object(row)
        })
        .collect()
}

fn for_ticket(rows: &[HostRow], ticket_id: &str) -> Vec<Value> {
    merge_requests(rows, |pr| pr.jira_issues.iter().any(|t| t.id == ticket_id))
}

/// One line on the phone and browser Work page.
#[derive(Serialize)]
pub struct WorkRow {
    title: String,
    note: String,
    url: String,
    late: bool,
}

/// The owner's open tickets, tasks and merge requests. A source that fails adds
/// a line to `errors` and leaves the others in place.
#[derive(Serialize, Default)]
pub struct Work {
    review: Vec<WorkRow>,
    mine: Vec<WorkRow>,
    tickets: Vec<WorkRow>,
    tasks: Vec<WorkRow>,
    errors: Vec<String>,
}

fn text<'a>(row: &'a Value, field: &str) -> &'a str {
    row.get(field).and_then(Value::as_str).unwrap_or("")
}

fn joined(parts: &[&str]) -> String {
    let kept: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    kept.join(" \u{b7} ")
}

/// Open tickets or tasks: started ones first, then by due date.
fn work_rows(mut rows: Vec<Value>, today: &str) -> Vec<WorkRow> {
    rows.retain(|r| !matches!(text(r, "stateType"), "completed" | "canceled"));
    let due = |r: &Value| {
        Some(text(r, "dueDate"))
            .filter(|d| !d.is_empty())
            .map(str::to_owned)
    };
    rows.sort_by_key(|r| {
        (
            text(r, "stateType") != "started",
            due(r).unwrap_or_else(|| "9999".into()),
        )
    });
    rows.iter()
        .take(MAX_ROWS)
        .map(|r| {
            let day = text(r, "dueDate");
            let due_note = if day.is_empty() {
                String::new()
            } else {
                format!("due {day}")
            };
            WorkRow {
                title: text(r, "title").to_owned(),
                note: joined(&[text(r, "identifier"), text(r, "stateName"), &due_note]),
                url: text(r, "url").to_owned(),
                late: !day.is_empty() && day < today,
            }
        })
        .collect()
}

fn merge_request_rows(rows: &Value) -> Vec<WorkRow> {
    rows.as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let id = format!("{}#{}", text(r, "repo"), r["number"]);
            let state = if text(r, "status") == "draft" {
                "draft"
            } else {
                text(r, "reviewDecision")
            };
            WorkRow {
                title: text(r, "title").to_owned(),
                note: joined(&[&id, &state.to_lowercase().replace('_', " ")]),
                url: text(r, "url").to_owned(),
                late: matches!(text(r, "pipeline"), "failure" | "failed"),
            }
        })
        .collect()
}

fn values(rows: &impl Serialize) -> Vec<Value> {
    match serde_json::to_value(rows) {
        Ok(Value::Array(rows)) => rows,
        _ => Vec::new(),
    }
}

async fn linear_mine(app: &AppHandle) -> Result<Vec<Value>, String> {
    let me = commands::get_me(app.state())
        .await
        .map_err(|e| e.to_string())?
        .ok_or("your account is not known yet; sync in Astryn")?;
    let args = commands::UnscheduledArgs {
        team_id: None,
        assignee_id: Some(me.viewer_id),
        project_id: None,
    };
    let issues = commands::list_issues(app.state(), args)
        .await
        .map_err(|e| e.to_string())?;
    Ok(values(&issues))
}

pub(crate) async fn overview(app: &AppHandle, state: &AppState) -> Work {
    let mut work = Work::default();
    let today = time::OffsetDateTime::now_utc()
        .to_offset(time::UtcOffset::from_hms(6, 0, 0).expect("valid offset"))
        .date()
        .to_string();
    let err = |e: commands::CmdError| e.to_string();

    let mut tickets = Vec::new();
    if state.module_active(ModuleId::Linear) {
        match linear_mine(app).await {
            Ok(rows) => tickets.extend(rows),
            Err(e) => work.errors.push(format!("Linear: {e}")),
        }
    }
    if state.module_active(ModuleId::Jira) {
        match list_tickets(app, state, json!({})).await {
            Ok(rows) => tickets.extend(values(&rows)),
            Err(e) => work.errors.push(format!("Jira: {e}")),
        }
    }
    work.tickets = work_rows(tickets, &today);

    let mut tasks = Vec::new();
    if state.module_active(ModuleId::GoogleTasks) {
        let list = commands::google_tasks::list_google_tasks(app.state(), Default::default());
        match list.await.map_err(err) {
            Ok(rows) => tasks.extend(values(&rows)),
            Err(e) => work.errors.push(format!("Google Tasks: {e}")),
        }
    }
    if state.module_active(ModuleId::LocalTasks) {
        let list = commands::local_tasks::list_local_tasks(app.state(), Default::default());
        match list.await.map_err(err) {
            Ok(rows) => tasks.extend(values(&rows)),
            Err(e) => work.errors.push(format!("Local tasks: {e}")),
        }
    }
    work.tasks = work_rows(tasks, &today);

    for (scope, target) in [("needs_review", &mut work.review), ("mine", &mut work.mine)] {
        match list_merge_requests(app, state, json!({ "scope": scope })).await {
            Ok(rows) => *target = merge_request_rows(&rows),
            Err(e) => work.errors.push(format!("Merge requests: {e}")),
        }
    }
    work.errors.dedup();
    work
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TicketArgs {
    mine: Option<bool>,
    include_done: Option<bool>,
}

pub async fn list_tickets(app: &AppHandle, state: &AppState, args: Value) -> R {
    let a = parse::<TicketArgs>(args)?;
    let mut filters = jdb::Filters::default();
    if a.mine.unwrap_or(true) {
        let me = commands::jira::get_jira_me(app.state())
            .await
            .map_err(|e| e.to_string())?
            .ok_or("Astryn doesn't know your Jira account yet. Connect Jira in Settings.")?;
        filters.assignee_id = Some(me.viewer_id);
    }
    let tasks = commands::jira::list_jira_tasks(app.state(), filters)
        .await
        .map_err(|e| e.to_string())?;
    let prs = pull_requests(app, state).await?;
    let rows: Vec<Value> = tasks
        .iter()
        .filter(|t| {
            a.include_done == Some(true)
                || !matches!(t.issue.state_type.as_str(), "completed" | "canceled")
        })
        .take(MAX_ROWS)
        .map(|t| {
            let mut row = pick(
                t,
                &[
                    "identifier",
                    "title",
                    "stateName",
                    "stateType",
                    "priority",
                    "dueDate",
                    "cycleName",
                    "assigneeName",
                    "url",
                    "updatedAt",
                ],
            );
            row.insert("mergeRequests".into(), json!(for_ticket(&prs, &t.issue.id)));
            Value::Object(row)
        })
        .collect();
    Ok(json!(rows))
}

#[derive(Deserialize)]
struct KeyArgs {
    key: String,
}

pub async fn get_ticket(app: &AppHandle, state: &AppState, args: Value) -> R {
    let key = parse::<KeyArgs>(args)?.key;
    let id = jdb::id_for_key(&state.pool, key.trim())
        .await
        .map_err(|_| "Internal error.")?
        .ok_or("No synced Jira ticket has that key.")?;
    let mut ticket = out(commands::jira::get_jira_issue_detail(app.state(), id.clone()).await)?;
    let prs = pull_requests(app, state).await?;
    if let Value::Object(map) = &mut ticket {
        map.insert("mergeRequests".into(), json!(for_ticket(&prs, &id)));
    }
    Ok(ticket)
}

#[derive(Deserialize)]
struct MergeRequestsArgs {
    scope: Option<String>,
}

pub async fn list_merge_requests(app: &AppHandle, state: &AppState, args: Value) -> R {
    let scope = parse::<MergeRequestsArgs>(args)?.scope;
    let scope = scope.as_deref().unwrap_or("mine");
    if !["mine", "needs_review", "merged", "all"].contains(&scope) {
        return Err(format!("Unknown scope \"{scope}\"."));
    }
    let rows = pull_requests(app, state).await?;
    Ok(json!(merge_requests(&rows, |pr| {
        scope == "all" || pr.bucket == scope
    })))
}

#[derive(Deserialize)]
struct MergeRequestArgs {
    provider: String,
    repo: String,
    number: i64,
}

pub async fn get_merge_request(app: &AppHandle, args: Value) -> R {
    let a = parse::<MergeRequestArgs>(args)?;
    let s = || app.state();
    match a.provider.as_str() {
        "gitlab" => out(commands::gitlab::get_gitlab_mr_detail(s(), a.repo, a.number).await),
        "github" => out(commands::github::get_github_pr_detail(s(), a.repo, a.number).await),
        "bitbucket" => {
            out(commands::bitbucket::get_bitbucket_pr_detail(s(), a.repo, a.number).await)
        }
        other => Err(format!("Unknown provider \"{other}\".")),
    }
}

fn cut_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

fn chat_source_module(source: &str) -> Result<ModuleId, String> {
    match source {
        "google-chat" => Ok(ModuleId::GoogleChat),
        "slack" => Ok(ModuleId::Slack),
        "teams" => Ok(ModuleId::Teams),
        other => Err(format!("Unknown chat source \"{other}\".")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListChatsArgs {
    source: Option<String>,
    unread_only: Option<bool>,
    person: Option<String>,
}

pub(super) fn check_list_chats_args(args: Value) -> Result<(), String> {
    let a = parse::<ListChatsArgs>(args)?;
    if let Some(ref s) = a.source {
        chat_source_module(s)?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetChatArgs {
    source: String,
    conversation_id: String,
}

pub(super) fn check_get_chat_args(args: Value) -> Result<(), String> {
    let a = parse::<GetChatArgs>(args)?;
    chat_source_module(&a.source)?;
    if a.conversation_id.trim().is_empty() {
        return Err("conversationId is required.".to_string());
    }
    Ok(())
}

fn push_conv(out: &mut Vec<Value>, source: &str, c: &tdb::ChatConversationRow, unread_only: bool) {
    if unread_only && c.unread_count == 0 && !c.has_mention && c.unread_threads == 0 {
        return;
    }
    let mut row = Map::new();
    row.insert("source".into(), json!(source));
    row.insert("id".into(), json!(c.id));
    if let Some(name) = &c.name {
        row.insert("name".into(), json!(name));
    }
    row.insert("kind".into(), json!(c.kind));
    row.insert("unreadCount".into(), json!(c.unread_count));
    if let Some(snippet) = &c.latest_snippet {
        row.insert(
            "latestSnippet".into(),
            json!(cut_chars(snippet, MAX_CHAT_SNIPPET_CHARS)),
        );
    }
    if let Some(ts) = &c.latest_ts {
        row.insert("time".into(), json!(ts));
    }
    out.push(Value::Object(row));
}

fn push_slack_conv(out: &mut Vec<Value>, c: &sdb::ConversationRow, unread_only: bool) {
    if unread_only && c.unread_count == 0 && !c.has_mention && c.unread_threads == 0 {
        return;
    }
    let mut row = Map::new();
    row.insert("source".into(), json!("slack"));
    row.insert("id".into(), json!(c.id));
    if let Some(name) = &c.name {
        row.insert("name".into(), json!(name));
    }
    row.insert("kind".into(), json!(c.kind));
    row.insert("unreadCount".into(), json!(c.unread_count));
    if let Some(snippet) = &c.latest_snippet {
        row.insert(
            "latestSnippet".into(),
            json!(cut_chars(snippet, MAX_CHAT_SNIPPET_CHARS)),
        );
    }
    if let Some(ts) = &c.latest_ts {
        row.insert("time".into(), json!(ts));
    }
    out.push(Value::Object(row));
}

fn push_mention(
    out: &mut Vec<Value>,
    source: &str,
    conv_name: Option<&str>,
    conv_id: &str,
    who: Option<&str>,
    text: Option<&str>,
    time: &str,
) {
    let mut row = Map::new();
    row.insert("source".into(), json!(source));
    row.insert("conversation".into(), json!(conv_name.unwrap_or(conv_id)));
    if let Some(who) = who {
        row.insert("who".into(), json!(who));
    }
    if let Some(text) = text {
        row.insert(
            "text".into(),
            json!(cut_chars(text, MAX_CHAT_SNIPPET_CHARS)),
        );
    }
    if !time.is_empty() {
        row.insert("time".into(), json!(time));
    }
    out.push(Value::Object(row));
}

pub async fn list_chats(state: &AppState, args: Value) -> R {
    let a = parse::<ListChatsArgs>(args)?;
    let person = a.person.as_deref().map(str::trim).filter(|p| !p.is_empty());
    // A search is for the conversation, read or not.
    let unread_only = a.unread_only.unwrap_or(person.is_none());
    let mut searched_live = false;
    let mut notes: Vec<&'static str> = Vec::new();
    let wanted: Vec<ModuleId> = match a.source {
        Some(ref s) => {
            let module = chat_source_module(s)?;
            if !state.module_active(module) {
                return Err(format!("Chat source \"{s}\" is turned off."));
            }
            vec![module]
        }
        None => [ModuleId::GoogleChat, ModuleId::Slack, ModuleId::Teams]
            .into_iter()
            .filter(|m| state.module_active(*m))
            .collect(),
    };

    let include_tracker = state.capability(Capability::Tracker);
    let db_err = |_| "Internal error.".to_string();
    let mut not_connected: Vec<&'static str> = Vec::new();
    let mut conversations: Vec<Value> = Vec::new();
    let mut mentions: Vec<Value> = Vec::new();

    for module in wanted {
        match module {
            ModuleId::GoogleChat => {
                if gdb::accounts_for_service(&state.pool, ModuleId::GoogleChat)
                    .await
                    .map_err(db_err)?
                    .is_empty()
                {
                    not_connected.push("google-chat");
                    continue;
                }
                let convs = gcdb::list_conversations(&state.pool)
                    .await
                    .map_err(db_err)?;
                let live = async {
                    let (api, me) = google_chat::live_account(state).await?;
                    google_chat::live_conversations(api.as_ref(), me.as_deref(), person).await
                }
                .await;
                match live {
                    Ok(live) => {
                        searched_live = true;
                        if person.is_some() {
                            if live.is_empty() {
                                notes.push("No Google Chat conversation with that name among the 100 most recently active.");
                            }
                        } else if live.len() == google_chat::LIVE_SPACES {
                            notes.push("Only the most recently active Google Chat conversations are listed. Pass person to search further back.");
                        }
                        for c in live {
                            let unread = convs
                                .iter()
                                .find(|s| s.id == c.id)
                                .map_or(0, |s| s.unread_count);
                            // Read ones are listed unless only unread were asked for.
                            if a.unread_only == Some(true) && unread == 0 {
                                continue;
                            }
                            conversations.push(json!({
                                "source": "google-chat",
                                "id": c.id,
                                "name": c.name,
                                "kind": c.kind,
                                "unreadCount": unread,
                                "latestSnippet": c.snippet.map(|s| cut_chars(&s, MAX_CHAT_SNIPPET_CHARS)),
                                "time": c.time,
                            }));
                        }
                    }
                    Err(_) => {
                        notes.push("Google Chat could not be read now: only saved unread messages are listed.");
                        for c in &convs {
                            push_conv(&mut conversations, "google-chat", c, unread_only);
                        }
                    }
                }
                for m in gcdb::list_mentions(&state.pool).await.map_err(db_err)? {
                    let conv_name = convs
                        .iter()
                        .find(|c| c.id == m.conversation_id)
                        .and_then(|c| c.name.as_deref());
                    push_mention(
                        &mut mentions,
                        "google-chat",
                        conv_name,
                        &m.conversation_id,
                        m.user_name.as_deref(),
                        m.text.as_deref(),
                        &m.created_at,
                    );
                }
            }
            ModuleId::Slack => {
                notes.push("Slack lists only what was synced as unread.");
                if sdb::load_slack_identity(&state.pool)
                    .await
                    .map_err(db_err)?
                    .is_none()
                {
                    not_connected.push("slack");
                    continue;
                }
                let convs = sdb::list_conversations(&state.pool).await.map_err(db_err)?;
                for c in &convs {
                    push_slack_conv(&mut conversations, c, unread_only);
                }
                for m in sdb::list_mentions(&state.pool, include_tracker)
                    .await
                    .map_err(db_err)?
                {
                    let conv_name = convs
                        .iter()
                        .find(|c| c.id == m.conversation_id)
                        .and_then(|c| c.name.as_deref());
                    push_mention(
                        &mut mentions,
                        "slack",
                        conv_name,
                        &m.conversation_id,
                        m.user_name.as_deref(),
                        m.text.as_deref(),
                        &m.created_at,
                    );
                }
            }
            ModuleId::Teams => {
                notes.push("Teams lists only what was synced as unread.");
                if tdb::load_identity(&state.pool)
                    .await
                    .map_err(db_err)?
                    .is_none()
                {
                    not_connected.push("teams");
                    continue;
                }
                let convs = tdb::list_conversations(&state.pool).await.map_err(db_err)?;
                for c in &convs {
                    push_conv(&mut conversations, "teams", c, unread_only);
                }
                for m in tdb::list_mentions(&state.pool, include_tracker)
                    .await
                    .map_err(db_err)?
                {
                    let conv_name = convs
                        .iter()
                        .find(|c| c.id == m.conversation_id)
                        .and_then(|c| c.name.as_deref());
                    push_mention(
                        &mut mentions,
                        "teams",
                        conv_name,
                        &m.conversation_id,
                        m.user_name.as_deref(),
                        m.text.as_deref(),
                        &m.created_at,
                    );
                }
            }
            _ => {}
        }
    }

    if let Some(wanted) = person.map(str::to_lowercase) {
        // Live Google Chat rows are already searched, by sender as well as name.
        conversations.retain(|c| {
            (searched_live && c["source"] == "google-chat")
                || c["name"]
                    .as_str()
                    .is_some_and(|name| name.to_lowercase().contains(&wanted))
        });
        mentions.clear();
    }

    // Cap total rows across conversations and mentions at MAX_CHAT_ROWS (50).
    let mut remaining = MAX_CHAT_ROWS;
    mentions.truncate(remaining);
    remaining = remaining.saturating_sub(mentions.len());
    conversations.truncate(remaining);

    Ok(json!({
        "conversations": conversations,
        "mentions": mentions,
        "notConnected": not_connected,
        "notes": notes,
    }))
}

fn format_chat_messages(
    messages: Vec<(Option<String>, Option<String>, String, bool)>,
) -> Vec<Value> {
    let start = messages.len().saturating_sub(MAX_CHAT_MESSAGES);
    messages
        .into_iter()
        .skip(start)
        .map(|(who, text, created_at, is_mention)| {
            let mut row = Map::new();
            if let Some(w) = who {
                row.insert("who".into(), json!(w));
            }
            if let Some(t) = text {
                row.insert("text".into(), json!(cut_chars(&t, MAX_CHAT_MESSAGE_CHARS)));
            }
            if !created_at.is_empty() {
                row.insert("time".into(), json!(created_at));
            }
            if is_mention {
                row.insert("isMention".into(), json!(true));
            }
            Value::Object(row)
        })
        .collect()
}

pub async fn get_chat(state: &AppState, args: Value) -> R {
    let a = parse::<GetChatArgs>(args)?;
    let module = chat_source_module(&a.source)?;
    if !state.module_active(module) {
        return Err(format!("Chat source \"{}\" is turned off.", a.source));
    }
    let cid = a.conversation_id.trim();
    if cid.is_empty() {
        return Err("conversationId is required.".to_string());
    }
    let include_tracker = state.capability(Capability::Tracker);
    let db_err = |_| "Internal error.".to_string();

    let rows: Vec<(Option<String>, Option<String>, String, bool)> = match module {
        ModuleId::GoogleChat => {
            let live = async {
                let (api, me) = google_chat::live_account(state).await?;
                google_chat::live_messages(api.as_ref(), cid, me.as_deref(), MAX_CHAT_MESSAGES)
                    .await
            }
            .await;
            match live {
                Ok(rows) => rows,
                Err(_) => gcdb::list_space_messages(&state.pool, cid)
                    .await
                    .map_err(db_err)?
                    .into_iter()
                    .map(|m| (m.user_name, m.text, m.created_at, m.is_mention))
                    .collect(),
            }
        }
        ModuleId::Slack => sdb::list_all_conversation_messages(&state.pool, cid, include_tracker)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|m| (m.user_name, m.text, m.created_at, m.is_mention))
            .collect(),
        ModuleId::Teams => tdb::list_chat_messages(&state.pool, cid, include_tracker)
            .await
            .map_err(db_err)?
            .into_iter()
            .map(|m| (m.user_name, m.text, m.created_at, m.is_mention))
            .collect(),
        _ => return Err(format!("Unknown chat source \"{}\".", a.source)),
    };
    if rows.is_empty() {
        return Err("Conversation not found in cache.".to_string());
    }
    Ok(json!({
        "source": a.source,
        "conversationId": cid,
        "messages": format_chat_messages(rows),
    }))
}

pub async fn list_linear_inbox(state: &AppState) -> R {
    if !state.module_active(ModuleId::Linear) {
        return Err("Linear is turned off.".to_string());
    }
    // Read live and never stored, so it always belongs to the connected workspace.
    let auth = crate::commands::authed(state)
        .await
        .map_err(|e| e.to_string())?;
    let page = state
        .linear
        .notifications(&auth)
        .await
        .map_err(|e| crate::commands::CmdError::from(e).to_string())?;
    Ok(linear_inbox_rows(&page.notifications))
}

fn linear_inbox_rows(notifications: &[ParsedNotification]) -> Value {
    notifications
        .iter()
        .take(MAX_LINEAR_NOTIFICATIONS)
        .map(|n| {
            json!({
                "kind": n.kind,
                "actor": n.actor_name,
                "issueIdentifier": n.issue_identifier,
                "issueTitle": n.issue_title,
                "time": n.created_at,
                "read": n.read,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_rows_put_started_first_then_by_due_date_and_drop_finished() {
        let row = |title: &str, state: &str, due: Value| json!({ "title": title, "stateType": state, "dueDate": due, "url": "u" });
        let rows = work_rows(
            vec![
                row("later", "unstarted", json!("2027-02-01")),
                row("done", "completed", Value::Null),
                row("late", "unstarted", json!("2026-12-01")),
                row("doing", "started", Value::Null),
            ],
            "2027-01-01",
        );
        let seen: Vec<(&str, bool)> = rows.iter().map(|r| (r.title.as_str(), r.late)).collect();
        assert_eq!(seen, [("doing", false), ("late", true), ("later", false)]);
    }
    use crate::db::code_host as ch;

    #[tokio::test]
    async fn merge_requests_are_listed_once_with_pipeline_and_tickets() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        sqlx::query("INSERT INTO jira_issues (id, identifier, title, url, created_at, updated_at) VALUES ('jr_1','PROJ-1','x','u','t','t')")
            .execute(&pool).await.unwrap();
        for (id, bucket, branch, updated) in [
            ("g/a#1", "mine", "PROJ-1", "2026-12-01"),
            ("g/a#1", "repo:g/a", "PROJ-1", "2026-12-01"),
            ("g/a#2", "merged", "proj-1-more", "2026-12-02"),
            ("g/a#3", "needs_review", "other", "2026-12-03"),
        ] {
            sqlx::query("INSERT INTO gitlab_mrs (id, bucket, repo, number, title, draft, ci_status, branch, updated_at, synced_at) VALUES (?1,?2,'g/a',1,'t',0,'failure',?3,?4,'now')")
                .bind(id).bind(bucket).bind(branch).bind(updated)
                .execute(&pool).await.unwrap();
        }
        let mut prs = ch::list_rows(&pool, ch::GITLAB, false).await.unwrap();
        ch::link_jira(&pool, &mut prs).await.unwrap();
        let rows: Vec<HostRow> = prs.into_iter().map(|pr| ("gitlab", pr)).collect();

        assert_eq!(merge_requests(&rows, |_| true).len(), 3);
        let linked = for_ticket(&rows, "jr_1");
        assert_eq!(linked.len(), 2);
        assert_eq!(linked[0]["status"], "merged");
        assert!(linked[0].get("pipeline").is_none());
        assert_eq!(linked[1]["pipeline"], "failure");
        assert_eq!(linked[1]["tickets"], json!(["PROJ-1"]));
        // Internal columns stay out.
        assert!(linked[1].get("bucket").is_none() && linked[1].get("id").is_none());

        assert_eq!(
            jdb::id_for_key(&pool, "proj-1").await.unwrap().as_deref(),
            Some("jr_1")
        );
        assert_eq!(jdb::id_for_key(&pool, "PROJ-2").await.unwrap(), None);
    }

    #[tokio::test]
    async fn list_chats_respects_modules_reports_not_connected_and_caps_rows_and_text() {
        let (_d, state) =
            crate::commands::test_state(&[ModuleId::GoogleChat, ModuleId::Slack]).await;
        // Google Chat is on but not connected; Slack is connected.
        sdb::save_slack_identity(&state.pool, "U1", "T1", "https://acme.slack.com/", None)
            .await
            .unwrap();
        let long_text = "x".repeat(400);
        let convs: Vec<sdb::ConversationInsert> = (0..35)
            .map(|i| sdb::ConversationInsert {
                id: format!("C{i}"),
                kind: "dm".into(),
                name: Some(format!("User {i}")),
                partner_user_id: None,
                unread_count: if i < 30 { 1 } else { 0 },
                has_mention: false,
                unread_threads: 0,
                last_read_ts: None,
                latest_ts: Some(format!("{i}.0")),
                latest_snippet: Some(long_text.clone()),
            })
            .collect();
        let msgs: Vec<sdb::MessageInsert> = (0..25)
            .map(|i| sdb::MessageInsert {
                conversation_id: "C0".into(),
                ts: format!("100.{i:02}"),
                thread_ts: None,
                user_id: Some("U2".into()),
                user_name: Some("Bob".into()),
                user_avatar: None,
                text: Some(long_text.clone()),
                is_mention: true,
                is_unread: true,
                linear_identifier: None,
                created_at: format!("2026-12-01T00:00:{i:02}Z"),
                raw_json: None,
            })
            .collect();
        sdb::replace_catchup(&state.pool, &convs, &msgs, &[], "now")
            .await
            .unwrap();

        let got = list_chats(&state, json!({})).await.unwrap();
        assert_eq!(got["notConnected"], json!(["google-chat"]));
        let m_len = got["mentions"].as_array().unwrap().len();
        let c_len = got["conversations"].as_array().unwrap().len();
        assert_eq!(m_len + c_len, 50);
        assert_eq!(
            got["mentions"][0]["text"].as_str().unwrap().chars().count(),
            300
        );

        // Asking for a turned-off source fails.
        assert!(list_chats(&state, json!({ "source": "teams" }))
            .await
            .is_err());
        assert!(
            get_chat(&state, json!({ "source": "teams", "conversationId": "C0" }))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn get_chat_returns_last_forty_newest_last_and_cuts_at_thousand_chars() {
        let (_d, state) = crate::commands::test_state(&[ModuleId::Teams]).await;
        let long = "z".repeat(1_200);
        let msgs: Vec<tdb::MessageInsert> = (0..45)
            .map(|i| tdb::MessageInsert {
                chat_id: "chat-1".into(),
                id: format!("m{i:02}"),
                user_id: Some("u2".into()),
                user_name: Some("Sam".into()),
                text: Some(long.clone()),
                is_mention: i == 44,
                linear_identifier: None,
                created_at: format!("2026-12-01T00:00:{i:02}Z"),
            })
            .collect();
        tdb::replace_catchup(&state.pool, &[], &msgs, "now")
            .await
            .unwrap();

        let got = get_chat(
            &state,
            json!({ "source": "teams", "conversationId": "chat-1" }),
        )
        .await
        .unwrap();
        let list = got["messages"].as_array().unwrap();
        assert_eq!(list.len(), 40);
        assert_eq!(list[0]["time"], "2026-12-01T00:00:05Z");
        assert_eq!(list[39]["time"], "2026-12-01T00:00:44Z");
        assert_eq!(list[39]["isMention"], true);
        assert_eq!(list[0]["text"].as_str().unwrap().chars().count(), 1_000);

        // Missing conversation is refused.
        assert!(get_chat(
            &state,
            json!({ "source": "teams", "conversationId": "missing" })
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn linear_inbox_is_capped_and_refused_when_linear_is_off() {
        let items: Vec<ParsedNotification> = (0..55)
            .map(|i| ParsedNotification {
                id: format!("n{i}"),
                kind: "issueCommentMention".into(),
                created_at: "2026-12-01T00:00:00Z".into(),
                read: false,
                actor_name: Some("Ada".into()),
                issue_id: format!("i{i}"),
                issue_identifier: format!("ENG-{i}"),
                issue_title: format!("Title {i}"),
                issue_state_type: "started".into(),
                issue_state_color: "#fff".into(),
                issue_project_name: None,
            })
            .collect();
        let got = linear_inbox_rows(&items);
        assert_eq!(got.as_array().unwrap().len(), 50);
        assert_eq!(got[0]["actor"], "Ada");
        assert_eq!(got[0]["issueIdentifier"], "ENG-0");

        let (_d, off) = crate::commands::test_state(&[ModuleId::Slack]).await;
        assert!(list_linear_inbox(&off).await.is_err());
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FreeTimeArgs {
    from: String,
    to: String,
    minutes: i64,
    day_start: Option<String>,
    day_end: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSearchArgs {
    query: String,
    days: Option<i64>,
}

const MAX_FREE_DAYS: i64 = 14;

fn clock_time(text: &str) -> Option<time::Time> {
    let (h, m) = text.split_once(':')?;
    time::Time::from_hms(h.parse().ok()?, m.parse().ok()?, 0).ok()
}

/// Free slots from Google's own busy times, across every shown calendar.
pub async fn find_free_time(state: &AppState, args: Value) -> R {
    use crate::google::calendar_edit::free_slots;
    let a = parse::<FreeTimeArgs>(args)?;
    let day = |t: &str| {
        time::Date::parse(t, &time::format_description::well_known::Iso8601::DATE)
            .map_err(|_| "Dates must be YYYY-MM-DD.".to_string())
    };
    let (first, last) = (day(&a.from)?, day(&a.to)?);
    if last < first || (last - first).whole_days() > MAX_FREE_DAYS {
        return Err("The range must be at most 14 days.".to_string());
    }
    if !(15..=480).contains(&a.minutes) {
        return Err("minutes must be 15 to 480.".to_string());
    }
    let hour = |t: &Option<String>, default: &str| {
        clock_time(t.as_deref().unwrap_or(default))
            .ok_or_else(|| "Times must be HH:MM.".to_string())
    };
    let open = hour(&a.day_start, "09:00")?;
    let close = hour(&a.day_end, "18:00")?;
    if close <= open {
        return Err("dayEnd must be after dayStart.".to_string());
    }
    let offset = crate::assistant::approvals::dhaka_offset();
    let rfc = |t: time::OffsetDateTime| crate::google::calendar::format_instant(t);
    let time_min = rfc(first.with_time(open).assume_offset(offset));
    let time_max = rfc(last.with_time(close).assume_offset(offset));

    let calendars = gdb::list_calendars(&state.pool)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let mut by_account: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for c in calendars.iter().filter(|c| c.selected) {
        by_account.entry(&c.account_id).or_default().push(&c.id);
    }
    if by_account.is_empty() {
        return Err("No calendar is shown in Astryn.".to_string());
    }
    let mut busy = Vec::new();
    let mut not_covered = Vec::new();
    for (account, ids) in by_account {
        let items: Vec<Value> = ids.iter().map(|id| json!({ "id": id })).collect();
        let body = json!({ "timeMin": time_min, "timeMax": time_max, "items": items });
        let url = format!("{}/freeBusy", crate::google::calendar::API);
        let reply = state
            .google
            .account(account)
            .send_json(reqwest::Method::POST, &url, Some(&body))
            .await
            .map_err(|e| crate::commands::google::map_google_err(e).to_string())?;
        for id in ids {
            let calendar = &reply["calendars"][id];
            if calendar.is_null() || calendar["errors"].is_array() {
                not_covered.push(id.to_string());
                continue;
            }
            for span in calendar["busy"].as_array().into_iter().flatten() {
                let at = |key: &str| {
                    span[key]
                        .as_str()
                        .and_then(crate::google::calendar::parse_instant)
                };
                if let (Some(start), Some(end)) = (at("start"), at("end")) {
                    busy.push((start, end));
                }
            }
        }
    }
    let slots = free_slots(
        &busy,
        (first, last),
        (open, close),
        offset,
        time::OffsetDateTime::now_utc(),
        a.minutes,
    );
    Ok(json!({ "free": slots, "calendarsNotCovered": not_covered }))
}

pub async fn search_chat_messages(state: &AppState, args: Value) -> R {
    let a = parse::<ChatSearchArgs>(args)?;
    let query = a.query.trim();
    if query.chars().count() < 2 {
        return Err("Search for at least 2 characters.".to_string());
    }
    let days = a.days.unwrap_or(30).clamp(1, 90);
    let since = time::OffsetDateTime::now_utc() - time::Duration::days(days);
    let (api, me) = google_chat::live_account(state)
        .await
        .map_err(|e| e.to_string())?;
    let hits = google_chat::live_search(api.as_ref(), me.as_deref(), query, since)
        .await
        .map_err(|e| e.to_string())?;
    let rows: Vec<Value> = hits
        .into_iter()
        .map(|h| {
            json!({
                "spaceId": h.space_id,
                "threadId": h.thread_id,
                "conversation": h.conversation,
                "from": h.who,
                "time": h.time,
                "text": cut_chars(&h.text, MAX_CHAT_SNIPPET_CHARS),
            })
        })
        .collect();
    Ok(json!({
        "messages": rows,
        "note": "Only the most recently active conversations were searched."
    }))
}
