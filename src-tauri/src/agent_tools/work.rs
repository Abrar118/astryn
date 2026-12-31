//! Read-only tools over the work caches: Jira tickets, merge requests with
//! their pipelines, and Google Chat mentions. They answer with a picked set of
//! fields, so a list stays short and a new cache column is never exposed by
//! accident.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

use super::tools::{out, parse, R};
use crate::commands::{self, AppState};
use crate::db::code_host::PrRow;
use crate::db::jira as jdb;
use crate::modules::ModuleId;

/// Rows per list, newest first.
const MAX_ROWS: usize = 100;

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

pub async fn list_chat_mentions(app: &AppHandle) -> R {
    let chat = commands::google_chat::get_google_chat_catchup(app.state())
        .await
        .map_err(|e| e.to_string())?;
    let mentions: Vec<Value> = chat
        .mentions
        .iter()
        .take(MAX_ROWS)
        .map(|m| {
            let mut row = pick(m, &["userName", "text", "createdAt"]);
            let space = chat
                .conversations
                .iter()
                .find(|c| c.id == m.conversation_id);
            if let Some(name) = space.and_then(|c| c.name.as_deref()) {
                row.insert("space".into(), json!(name));
            }
            Value::Object(row)
        })
        .collect();
    Ok(json!(mentions))
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
