//! Merge request list parsing and request paths.

use serde_json::Value;

use super::{
    account_avatar, account_login, page_items, percent_encode, project_api_path, str_at,
    GitlabError, PAGE_LEN,
};
use crate::code_host::{parse_project_path, ParsedPr, RepositoryName, Reviewer};
use crate::issue_ref::extract_linear_identifier;

/// Scope caps mirror GitHub's (300 most recently updated MRs per scope).
pub const PER_SCOPE_CAP: usize = 300;
/// Bound on pages read per scope: enough to fill the cap with room for
/// duplicates, while a server that never runs dry can't hold the lock forever.
pub const MR_MAX_PAGES: usize = PER_SCOPE_CAP / PAGE_LEN + 2;

pub const VIEWER_PATH: &str = "user";

const LIST_QUERY: &str = "state=opened&order_by=updated_at&sort=desc";

/// The authenticated account.
#[derive(Debug, Clone, PartialEq)]
pub struct Viewer {
    pub username: String,
}

pub fn parse_viewer(v: &Value) -> Result<Viewer, GitlabError> {
    Ok(Viewer {
        username: str_at(v, "username").ok_or(GitlabError::Malformed)?,
    })
}

/// Open MRs the viewer authored, across every project.
pub fn mine_path(page: usize) -> String {
    format!("merge_requests?scope=created_by_me&{LIST_QUERY}&per_page={PAGE_LEN}&page={page}")
}

/// The viewer's most recently updated merged MRs, one page.
pub const MERGED_PATH: &str =
    "merge_requests?scope=created_by_me&state=merged&order_by=updated_at&sort=desc&per_page=50&page=1";

/// Open MRs that list the viewer as a reviewer, across every project.
pub fn review_requests_path(viewer: &Viewer, page: usize) -> String {
    format!(
        "merge_requests?scope=all&reviewer_username={}&{LIST_QUERY}&per_page={PAGE_LEN}&page={page}",
        percent_encode(&viewer.username)
    )
}

/// Open MRs of one project (a favorite repository).
pub fn repo_mrs_path(repo: &RepositoryName, page: usize) -> String {
    format!(
        "{}/merge_requests?{LIST_QUERY}&per_page={PAGE_LEN}&page={page}",
        project_api_path(repo)
    )
}

/// `group/sub/project` from `references.full` (`group/sub/project!12`), else
/// from the MR's web URL (`https://host/group/sub/project/-/merge_requests/12`).
fn project_path(mr: &Value) -> Option<RepositoryName> {
    let from_reference = mr
        .get("references")
        .and_then(|r| str_at(r, "full"))
        .and_then(|full| full.rsplit_once('!').map(|(path, _)| path.to_string()));
    let path = from_reference.or_else(|| {
        let url = str_at(mr, "web_url")?;
        let after_scheme = url.split_once("://")?.1;
        let (_, path_and_rest) = after_scheme.split_once('/')?;
        Some(
            path_and_rest
                .split("/-/merge_requests/")
                .next()?
                .to_string(),
        )
    })?;
    parse_project_path(&path)
}

pub fn parse_reviewers(mr: &Value) -> Vec<Reviewer> {
    mr.get("reviewers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Reviewer {
                login: account_login(Some(r))?,
                avatar: account_avatar(Some(r)),
                // The REST list carries no per-reviewer verdict; the drawer
                // reads approvals live.
                state: "pending".into(),
            })
        })
        .collect()
}

/// `approved` when anyone approved, `review_required` while reviewers exist,
/// `None` with no reviewers at all.
pub fn review_decision(reviewers: &[Reviewer]) -> Option<String> {
    if reviewers.iter().any(|r| r.state == "approved") {
        Some("approved".into())
    } else if !reviewers.is_empty() {
        Some("review_required".into())
    } else {
        None
    }
}

/// GitLab pipeline status → the UI's `success | failure | pending | none`.
pub fn ci_status(status: Option<&str>) -> &'static str {
    match status {
        Some("success") => "success",
        Some("failed") => "failure",
        Some(
            "created" | "waiting_for_resource" | "preparing" | "pending" | "running" | "scheduled",
        ) => "pending",
        _ => "none",
    }
}

pub fn mergeable(mr: &Value) -> &'static str {
    if mr.get("has_conflicts").and_then(Value::as_bool) == Some(true)
        || mr.get("detailed_merge_status").and_then(Value::as_str) == Some("conflict")
    {
        "conflicting"
    } else if mr.get("detailed_merge_status").and_then(Value::as_str) == Some("mergeable") {
        "mergeable"
    } else {
        "unknown"
    }
}

/// `"12"` or `"1000+"` (the single-MR `changes_count`) → a number.
pub fn changes_count(mr: &Value) -> Option<i64> {
    str_at(mr, "changes_count")?
        .trim_end_matches('+')
        .parse()
        .ok()
}

/// One merge request object → the provider-neutral row. A missing iid or
/// project fails the page rather than silently dropping the MR.
pub fn parse_mr(mr: &Value) -> Result<ParsedPr, GitlabError> {
    let number = mr
        .get("iid")
        .and_then(Value::as_i64)
        .ok_or(GitlabError::Malformed)?;
    let repo = project_path(mr).ok_or(GitlabError::Malformed)?.canonical;
    let branch = str_at(mr, "source_branch");
    let title = str_at(mr, "title");
    let reviewers = parse_reviewers(mr);
    let draft = mr
        .get("draft")
        .or_else(|| mr.get("work_in_progress"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(ParsedPr {
        id: format!("{repo}#{number}"),
        repo,
        number,
        linear_identifier: extract_linear_identifier(
            branch.as_deref().unwrap_or(""),
            title.as_deref().unwrap_or(""),
        ),
        title,
        draft,
        mergeable: Some(mergeable(mr).into()),
        ci_status: Some(
            ci_status(
                mr.get("head_pipeline")
                    .and_then(|p| p.get("status"))
                    .and_then(Value::as_str),
            )
            .into(),
        ),
        review_decision: review_decision(&reviewers),
        author_login: account_login(mr.get("author")),
        author_avatar: account_avatar(mr.get("author")),
        comment_count: mr.get("user_notes_count").and_then(Value::as_i64),
        branch,
        base_branch: str_at(mr, "target_branch"),
        url: str_at(mr, "web_url"),
        updated_at: str_at(mr, "updated_at"),
        merged_at: str_at(mr, "merged_at"),
        additions: None,
        deletions: None,
        changed_files: changes_count(mr),
        reviewers,
    })
}

/// A list page → rows.
pub fn parse_mr_page(page: &Value) -> Result<Vec<ParsedPr>, GitlabError> {
    page_items(page)?.iter().map(parse_mr).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn user(name: &str) -> Value {
        json!({
            "id": 7, "username": name, "name": format!("{name} Name"),
            "avatar_url": format!("https://gitlab.com/uploads/{name}.png"),
            "web_url": format!("https://gitlab.com/{name}")
        })
    }

    /// Shaped like a GitLab `GET /merge_requests` list item.
    pub(crate) fn mr_json(iid: i64, project: &str) -> Value {
        json!({
            "id": 900 + iid,
            "iid": iid,
            "project_id": 42,
            "title": "ENG-12 Add widget",
            "state": "opened",
            "draft": false,
            "author": user("author"),
            "reviewers": [],
            "source_branch": "feature/eng-12-widget",
            "target_branch": "main",
            "user_notes_count": 4,
            "created_at": "2026-10-20T09:00:00.000Z",
            "updated_at": "2026-10-27T10:00:00.123Z",
            "merged_at": null,
            "detailed_merge_status": "mergeable",
            "has_conflicts": false,
            "web_url": format!("https://gitlab.com/{project}/-/merge_requests/{iid}"),
            "references": { "short": format!("!{iid}"), "full": format!("{project}!{iid}") }
        })
    }

    #[test]
    fn parses_list_item_fields_with_nested_groups() {
        let mut mr = mr_json(12, "acme/platform/api");
        mr["reviewers"] = json!([user("alice"), user("bob")]);
        let p = parse_mr(&mr).unwrap();
        assert_eq!(p.id, "acme/platform/api#12");
        assert_eq!(p.repo, "acme/platform/api");
        assert_eq!(p.number, 12);
        assert_eq!(p.title.as_deref(), Some("ENG-12 Add widget"));
        assert_eq!(p.branch.as_deref(), Some("feature/eng-12-widget"));
        assert_eq!(p.base_branch.as_deref(), Some("main"));
        assert_eq!(p.author_login.as_deref(), Some("author"));
        assert_eq!(p.author_avatar, None);
        assert_eq!(p.comment_count, Some(4));
        assert_eq!(
            p.url.as_deref(),
            Some("https://gitlab.com/acme/platform/api/-/merge_requests/12")
        );
        assert_eq!(p.linear_identifier.as_deref(), Some("ENG-12"));
        assert_eq!(p.mergeable.as_deref(), Some("mergeable"));
        assert_eq!(p.ci_status.as_deref(), Some("none"));
        assert_eq!(p.updated_at.as_deref(), Some("2026-10-27T10:00:00.123Z"));
        assert!(!p.draft);
        assert_eq!(p.reviewers.len(), 2);
        assert_eq!(p.reviewers[0].login, "alice");
        assert_eq!(p.reviewers[0].state, "pending");
        assert_eq!(p.review_decision.as_deref(), Some("review_required"));
    }

    #[test]
    fn status_fields_map_to_the_shared_vocabulary() {
        let mut mr = mr_json(1, "a/b");
        mr["draft"] = json!(true);
        mr["has_conflicts"] = json!(true);
        mr["head_pipeline"] = json!({ "id": 5, "status": "failed" });
        mr["changes_count"] = json!("1000+");
        let p = parse_mr(&mr).unwrap();
        assert!(p.draft);
        assert_eq!(p.mergeable.as_deref(), Some("conflicting"));
        assert_eq!(p.ci_status.as_deref(), Some("failure"));
        assert_eq!(p.changed_files, Some(1000));
        assert_eq!(p.review_decision, None);

        assert_eq!(ci_status(Some("running")), "pending");
        assert_eq!(ci_status(Some("success")), "success");
        assert_eq!(ci_status(Some("canceled")), "none");
        assert_eq!(ci_status(None), "none");

        // Older instances only send `work_in_progress`.
        let mut old = mr_json(1, "a/b");
        old.as_object_mut().unwrap().remove("draft");
        old["work_in_progress"] = json!(true);
        assert!(parse_mr(&old).unwrap().draft);
    }

    #[test]
    fn project_falls_back_to_the_web_url() {
        let mut mr = mr_json(3, "acme/api");
        mr.as_object_mut().unwrap().remove("references");
        let p = parse_mr(&mr).unwrap();
        assert_eq!(p.repo, "acme/api");
        assert_eq!(p.id, "acme/api#3");
    }

    #[test]
    fn missing_iid_or_unsafe_project_is_malformed() {
        let mut no_iid = mr_json(1, "a/b");
        no_iid.as_object_mut().unwrap().remove("iid");
        assert!(parse_mr(&no_iid).is_err());
        assert!(parse_mr(&mr_json(1, "a/../b")).is_err());
        let mut no_project = mr_json(1, "a/b");
        no_project.as_object_mut().unwrap().remove("references");
        no_project.as_object_mut().unwrap().remove("web_url");
        assert!(parse_mr(&no_project).is_err());
        assert!(parse_mr_page(&json!({ "message": "500" })).is_err());
        assert_eq!(parse_mr_page(&json!([])).unwrap().len(), 0);
    }

    #[test]
    fn paths_request_open_mrs_with_encoded_segments() {
        let viewer = parse_viewer(&user("me.dev")).unwrap();
        assert_eq!(
            mine_path(2),
            "merge_requests?scope=created_by_me&state=opened&order_by=updated_at&sort=desc&per_page=100&page=2"
        );
        assert_eq!(
            review_requests_path(&viewer, 1),
            "merge_requests?scope=all&reviewer_username=me.dev&state=opened&order_by=updated_at&sort=desc&per_page=100&page=1"
        );
        let evil = Viewer {
            username: "a&b=c".into(),
        };
        assert!(review_requests_path(&evil, 1).contains("reviewer_username=a%26b%3Dc&"));
        assert_eq!(
            repo_mrs_path(&parse_project_path("acme/platform/api").unwrap(), 1),
            "projects/acme%2Fplatform%2Fapi/merge_requests?state=opened&order_by=updated_at&sort=desc&per_page=100&page=1"
        );
        assert!(parse_viewer(&json!({ "id": 1 })).is_err());
    }
}
