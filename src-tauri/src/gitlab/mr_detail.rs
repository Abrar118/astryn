//! Live MR detail: the MR object plus one bounded page each of notes, commits,
//! diffs, approvals and pipeline jobs, assembled into the shared `PrDetail`.

use serde_json::Value;

use super::mr_diff::parse_diff_page;
use super::mrs::{changes_count, parse_mr};
use super::{
    account_avatar, account_login, page_items, project_api_path, str_at, valid_iid, GitlabError,
};
use crate::code_host::{
    PrDetail, PrDetailCheck, PrDetailComment, PrDetailCommit, PrDetailFile, PrDetailReview,
    PrDetailTruncation, RepositoryName,
};

pub const NOTES_PER_PAGE: usize = 100;
pub const COMMITS_PER_PAGE: usize = 50;
pub const DIFFS_PER_PAGE: usize = 100;
pub const JOBS_PER_PAGE: usize = 100;

#[derive(Debug, Clone, PartialEq)]
pub struct DetailPaths {
    pub mr: String,
    pub notes: String,
    pub commits: String,
    pub diffs: String,
    pub approvals: String,
}

pub fn detail_paths(repo: &RepositoryName, iid: i64) -> Result<DetailPaths, GitlabError> {
    if !valid_iid(iid) {
        return Err(GitlabError::Malformed);
    }
    let base = format!("{}/merge_requests/{iid}", project_api_path(repo));
    Ok(DetailPaths {
        // Newest first, so a truncated page keeps the latest discussion.
        notes: format!("{base}/notes?order_by=created_at&sort=desc&per_page={NOTES_PER_PAGE}"),
        commits: format!("{base}/commits?per_page={COMMITS_PER_PAGE}"),
        diffs: format!("{base}/diffs?per_page={DIFFS_PER_PAGE}"),
        approvals: format!("{base}/approvals"),
        mr: base,
    })
}

/// The id of the MR's head pipeline, if it has one.
pub fn head_pipeline_id(mr: &Value) -> Option<i64> {
    mr.get("head_pipeline")
        .and_then(|p| p.get("id"))
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
}

pub fn jobs_path(repo: &RepositoryName, pipeline_id: i64) -> String {
    format!(
        "{}/pipelines/{pipeline_id}/jobs?per_page={JOBS_PER_PAGE}",
        project_api_path(repo)
    )
}

/// The raw responses a detail view is built from.
pub struct DetailPages {
    pub mr: Value,
    pub notes: Value,
    pub commits: Value,
    pub diffs: Value,
    pub approvals: Value,
    /// `[]` when the MR has no pipeline.
    pub jobs: Value,
}

fn id_string(v: &Value) -> Option<String> {
    match v.get("id") {
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

/// A full page means there may be more (GitLab paginates by headers, which a
/// body-only CLI call doesn't see).
fn maybe_more(page: &Value, per_page: usize) -> bool {
    page.as_array().is_some_and(|a| a.len() >= per_page)
}

fn parse_notes(page: &Value, mr_url: &str) -> Result<Vec<PrDetailComment>, GitlabError> {
    let mut out = Vec::new();
    for n in page_items(page)? {
        if n.get("system").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let id = id_string(n).ok_or(GitlabError::Malformed)?;
        let author = n.get("author");
        out.push(PrDetailComment {
            body: str_at(n, "body").unwrap_or_default(),
            created_at: str_at(n, "created_at").ok_or(GitlabError::Malformed)?,
            url: format!("{mr_url}#note_{id}"),
            author_login: account_login(author),
            author_avatar: account_avatar(author),
            id,
        });
    }
    Ok(out)
}

fn parse_commits(page: &Value) -> Result<Vec<PrDetailCommit>, GitlabError> {
    page_items(page)?
        .iter()
        .map(|c| {
            Ok(PrDetailCommit {
                oid: str_at(c, "id").ok_or(GitlabError::Malformed)?,
                headline: str_at(c, "title").unwrap_or_default(),
                committed_at: str_at(c, "committed_date")
                    .or_else(|| str_at(c, "created_at"))
                    .ok_or(GitlabError::Malformed)?,
                url: str_at(c, "web_url").unwrap_or_default(),
                author_name: str_at(c, "author_name"),
                // Commits carry a name and email, not a GitLab account.
                author_login: None,
                author_avatar: None,
            })
        })
        .collect()
}

/// GitLab job status → GitHub-shaped (status, conclusion) the UI reads.
fn job_state(status: &str, allow_failure: bool) -> (String, Option<String>) {
    match status {
        "success" => ("completed".into(), Some("success".into())),
        "failed" if allow_failure => ("completed".into(), Some("neutral".into())),
        "failed" => ("completed".into(), Some("failure".into())),
        "canceled" | "canceling" => ("completed".into(), Some("cancelled".into())),
        "skipped" => ("completed".into(), Some("skipped".into())),
        "running" => ("in_progress".into(), None),
        other => (other.replace('_', " "), None),
    }
}

fn parse_jobs(page: &Value) -> Result<Vec<PrDetailCheck>, GitlabError> {
    page_items(page)?
        .iter()
        .map(|j| {
            let allow_failure = j.get("allow_failure").and_then(Value::as_bool) == Some(true);
            let (status, conclusion) = job_state(
                &str_at(j, "status").ok_or(GitlabError::Malformed)?,
                allow_failure,
            );
            Ok(PrDetailCheck {
                name: str_at(j, "name").ok_or(GitlabError::Malformed)?,
                status,
                conclusion,
                details_url: str_at(j, "web_url"),
            })
        })
        .collect()
}

/// Approvals surface as reviews (GitLab approvals have no body; notes carry the
/// discussion). The approvals response has no timestamps, so the MR's
/// `updated_at` stands in.
fn parse_approvals(approvals: &Value, mr_url: &str, fallback_at: &str) -> Vec<PrDetailReview> {
    approvals
        .get("approved_by")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let login = account_login(a.get("user"))?;
            Some(PrDetailReview {
                id: format!("approval:{login}"),
                body: String::new(),
                state: "approved".into(),
                submitted_at: fallback_at.to_string(),
                url: mr_url.to_string(),
                author_avatar: account_avatar(a.get("user")),
                author_login: Some(login),
            })
        })
        .collect()
}

fn map_state(state: &str) -> &'static str {
    match state {
        "merged" => "MERGED",
        "closed" => "CLOSED",
        _ => "OPEN",
    }
}

pub fn parse_mr_detail(pages: &DetailPages) -> Result<PrDetail, GitlabError> {
    let mr = &pages.mr;
    let row = parse_mr(mr)?;
    let url = row.url.clone().ok_or(GitlabError::Malformed)?;
    let created_at = str_at(mr, "created_at").ok_or(GitlabError::Malformed)?;
    let updated_at = str_at(mr, "updated_at").ok_or(GitlabError::Malformed)?;
    let comments = parse_notes(&pages.notes, &url)?;
    let commits = parse_commits(&pages.commits)?;
    let diff_files = parse_diff_page(&pages.diffs, &url)?;
    let checks = parse_jobs(&pages.jobs)?;
    let reviews = parse_approvals(&pages.approvals, &url, &updated_at);
    let review_decision = if reviews.is_empty() {
        row.review_decision.clone()
    } else {
        Some("approved".to_string())
    };
    let files: Vec<PrDetailFile> = diff_files
        .iter()
        .map(|f| PrDetailFile {
            path: f.path.clone(),
            change_type: f.change_type.clone(),
            additions: f.additions,
            deletions: f.deletions,
        })
        .collect();
    Ok(PrDetail {
        repo: row.repo,
        number: row.number,
        title: row.title.unwrap_or_default(),
        url,
        state: map_state(&str_at(mr, "state").unwrap_or_default()).into(),
        draft: row.draft,
        mergeable: row.mergeable,
        review_decision,
        body: str_at(mr, "description").filter(|b| !b.is_empty()),
        created_at,
        updated_at,
        author_login: row.author_login,
        author_avatar: row.author_avatar,
        head_branch: row.branch,
        base_branch: row.base_branch,
        additions: files.iter().map(|f| f.additions).sum(),
        deletions: files.iter().map(|f| f.deletions).sum(),
        changed_files: changes_count(mr).unwrap_or(files.len() as i64),
        comment_count: row.comment_count.unwrap_or(comments.len() as i64),
        commit_count: commits.len() as i64,
        linear_identifier: row.linear_identifier,
        truncated: PrDetailTruncation {
            comments: maybe_more(&pages.notes, NOTES_PER_PAGE),
            reviews: false,
            commits: maybe_more(&pages.commits, COMMITS_PER_PAGE),
            files: maybe_more(&pages.diffs, DIFFS_PER_PAGE),
            checks: maybe_more(&pages.jobs, JOBS_PER_PAGE),
        },
        comments,
        reviews,
        commits,
        files,
        checks,
    })
}

#[cfg(test)]
mod tests {
    use super::super::mrs::tests::{mr_json, user};
    use super::*;
    use crate::code_host::parse_project_path;
    use serde_json::json;

    fn pages() -> DetailPages {
        let mut mr = mr_json(7, "acme/platform/api");
        mr["description"] = json!("Adds the **widget**.");
        mr["reviewers"] = json!([user("alice"), user("bob")]);
        mr["head_pipeline"] = json!({ "id": 55, "status": "failed" });
        mr["changes_count"] = json!("2");
        DetailPages {
            mr,
            notes: json!([
                { "id": 11, "body": "Looks good", "author": user("alice"), "system": false,
                  "created_at": "2026-10-26T10:00:00.000Z" },
                { "id": 12, "body": "approved this merge request", "author": user("alice"),
                  "system": true, "created_at": "2026-10-26T11:00:00.000Z" }
            ]),
            commits: json!([
                { "id": "abc123", "title": "Add widget", "message": "Add widget\n\nbody",
                  "committed_date": "2026-10-25T09:00:00.000Z", "author_name": "Alice A",
                  "web_url": "https://gitlab.com/acme/platform/api/-/commit/abc123" }
            ]),
            diffs: json!([
                { "old_path": "a.rs", "new_path": "a.rs", "new_file": false,
                  "renamed_file": false, "deleted_file": false,
                  "diff": "@@ -1 +1,2 @@\n-a\n+b\n+c\n" }
            ]),
            approvals: json!({ "approved_by": [{ "user": user("alice") }] }),
            jobs: json!([
                { "name": "test", "status": "failed", "allow_failure": false,
                  "web_url": "https://gitlab.com/j/1" },
                { "name": "lint", "status": "failed", "allow_failure": true },
                { "name": "build", "status": "success" },
                { "name": "deploy", "status": "waiting_for_resource" }
            ]),
        }
    }

    #[test]
    fn assembles_the_shared_detail_payload() {
        let d = parse_mr_detail(&pages()).unwrap();
        assert_eq!((d.repo.as_str(), d.number), ("acme/platform/api", 7));
        assert_eq!(d.state, "OPEN");
        assert_eq!(d.body.as_deref(), Some("Adds the **widget**."));
        assert_eq!(d.review_decision.as_deref(), Some("approved"));
        assert_eq!(d.mergeable.as_deref(), Some("mergeable"));
        assert_eq!(d.head_branch.as_deref(), Some("feature/eng-12-widget"));

        // System notes are activity noise, not comments.
        assert_eq!(d.comments.len(), 1);
        assert_eq!(d.comments[0].author_login.as_deref(), Some("alice"));
        assert_eq!(
            d.comments[0].url,
            "https://gitlab.com/acme/platform/api/-/merge_requests/7#note_11"
        );

        assert_eq!(d.commits[0].oid, "abc123");
        assert_eq!(d.commits[0].author_name.as_deref(), Some("Alice A"));

        assert_eq!(d.files.len(), 1);
        assert_eq!((d.additions, d.deletions, d.changed_files), (2, 1, 2));

        assert_eq!(d.reviews.len(), 1);
        assert_eq!(d.reviews[0].state, "approved");
        assert_eq!(d.reviews[0].author_login.as_deref(), Some("alice"));

        let c: Vec<_> = d
            .checks
            .iter()
            .map(|c| (c.status.as_str(), c.conclusion.as_deref()))
            .collect();
        assert_eq!(
            c,
            [
                ("completed", Some("failure")),
                ("completed", Some("neutral")),
                ("completed", Some("success")),
                ("waiting for resource", None),
            ]
        );
        assert!(!d.truncated.comments && !d.truncated.checks);
    }

    #[test]
    fn without_approvals_the_listed_reviewers_decide() {
        let mut p = pages();
        p.approvals = json!({ "approved_by": [] });
        assert_eq!(
            parse_mr_detail(&p).unwrap().review_decision.as_deref(),
            Some("review_required")
        );
        p.mr["reviewers"] = json!([]);
        assert_eq!(parse_mr_detail(&p).unwrap().review_decision, None);
    }

    #[test]
    fn merged_and_closed_map_and_full_pages_flag_truncation() {
        let mut p = pages();
        p.mr["state"] = json!("merged");
        assert_eq!(parse_mr_detail(&p).unwrap().state, "MERGED");
        p.mr["state"] = json!("closed");
        assert_eq!(parse_mr_detail(&p).unwrap().state, "CLOSED");
        p.commits = Value::Array(vec![p.commits[0].clone(); COMMITS_PER_PAGE]);
        assert!(parse_mr_detail(&p).unwrap().truncated.commits);
    }

    #[test]
    fn paths_encode_the_project_and_validate_the_iid() {
        let repo = parse_project_path("acme/platform/api").unwrap();
        let paths = detail_paths(&repo, 7).unwrap();
        assert_eq!(paths.mr, "projects/acme%2Fplatform%2Fapi/merge_requests/7");
        assert_eq!(
            paths.notes,
            "projects/acme%2Fplatform%2Fapi/merge_requests/7/notes?order_by=created_at&sort=desc&per_page=100"
        );
        assert!(paths.approvals.ends_with("/merge_requests/7/approvals"));
        assert_eq!(
            jobs_path(&repo, 55),
            "projects/acme%2Fplatform%2Fapi/pipelines/55/jobs?per_page=100"
        );
        assert!(detail_paths(&repo, 0).is_err());
        assert_eq!(head_pipeline_id(&pages().mr), Some(55));
        assert_eq!(head_pipeline_id(&json!({ "head_pipeline": null })), None);
    }
}
