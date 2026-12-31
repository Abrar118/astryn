//! Push a branch by exact HEAD commit and open a GitHub pull request or
//! GitLab merge request after explicit owner approval.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;

use super::projects;
use super::sessions::{self, CommandOutput, CommandRunner, SystemRunner};
use crate::code_host;
use crate::db::gitlab as gitlab_db;
use crate::gitlab::client::{valid_host, CreateMrError, GitlabClient, NewMergeRequest};
use crate::gitlab::{percent_encode, project_api_path, GitlabError};

pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_BODY_CHARS: usize = 20_000;
pub const MAX_COMMITS_SHOWN: usize = 20;
const MAX_CHANGED_FILES_SUMMARY_CHARS: usize = 4_000;
const MAX_SHORT_REASON_CHARS: usize = 300;
const MAX_REF_BYTES: usize = 255;
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

pub const BRANCH_CHANGED_MSG: &str = "The branch changed. Ask again.";
pub const DETACHED_HEAD_MSG: &str = "HEAD is detached. Check out a branch first.";
pub const PROTECTED_BRANCH_MSG: &str = "Refusing to push to a default or protected branch.";
pub const UNKNOWN_DEFAULT_BRANCH_MSG: &str = "Could not determine the remote's default branch.";
pub const NO_COMMITS_AHEAD_MSG: &str = "There are no commits ahead of the base branch.";
pub const BASE_NOT_FOUND_MSG: &str = "Base branch was not found locally.";
pub const BAD_REMOTE_MSG: &str = "Remote origin must be an https or ssh URL.";
pub const PUSH_ELSEWHERE_MSG: &str =
    "Remote origin pushes to a different address than it fetches from.";
pub const BAD_HOST_MSG: &str = "Remote origin host must be GitHub or GitLab.";
pub const BAD_REF_MSG: &str = "Branch or base name is not a valid Git ref.";
pub const GITLAB_SCOPE_MSG: &str = "GitLab did not allow this. The token needs the api scope.";
const INVALID_ARGS_MSG: &str = "Invalid arguments.";
const GIT_MISSING_MSG: &str = "Could not find git. Install it first.";

pub fn gitlab_not_connected_msg(host: &str) -> String {
    format!("Connect GitLab for {host} in Settings first.")
}

/// Split `host/group[/sub...]/project` into `(host, repo_path)`.
fn split_gitlab_repo_spec(repo_spec: &str) -> Result<(&str, &str), String> {
    let (host, repo_path) = repo_spec
        .split_once('/')
        .ok_or_else(|| BAD_REMOTE_MSG.to_string())?;
    if !valid_host(host) || code_host::parse_project_path(repo_path).is_none() {
        return Err(BAD_REMOTE_MSG.to_string());
    }
    Ok((host, repo_path))
}

/// API path for finding an already-open GitLab merge request on `branch`.
pub fn existing_mr_path(repo_path: &str, branch: &str) -> Result<String, String> {
    let repo =
        code_host::parse_project_path(repo_path).ok_or_else(|| BAD_REMOTE_MSG.to_string())?;
    Ok(format!(
        "{}/merge_requests?state=opened&source_branch={}&per_page=1",
        project_api_path(&repo),
        percent_encode(branch)
    ))
}

pub struct CreateMrParams<'a> {
    pub host: &'a str,
    pub repo_path: &'a str,
    pub source_branch: &'a str,
    pub target_branch: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub draft: bool,
}

pub type GitlabFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Narrow GitLab API access for opening merge requests, fakeable in tests.
pub trait GitlabMrClient: Send + Sync {
    /// Connected `(host, token)`, or `None` when GitLab is disabled or has no token.
    fn connection(&self) -> Option<(&str, &str)>;

    /// Existing open MR URL for `branch`, if any.
    fn existing_mr<'a>(
        &'a self,
        host: &'a str,
        token: &'a str,
        repo_path: &'a str,
        branch: &'a str,
    ) -> GitlabFuture<'a, Result<Option<String>, GitlabError>>;

    /// Create a merge request and return its `web_url` if GitLab included one.
    fn create_mr<'a>(
        &'a self,
        token: &'a str,
        params: CreateMrParams<'a>,
    ) -> GitlabFuture<'a, Result<Option<String>, CreateMrError>>;
}

pub struct SystemGitlabMrClient {
    connection: Option<(String, String)>,
    client: GitlabClient,
}

impl SystemGitlabMrClient {
    pub fn new(connection: Option<(String, String)>, client: GitlabClient) -> Self {
        Self { connection, client }
    }
}

impl GitlabMrClient for SystemGitlabMrClient {
    fn connection(&self) -> Option<(&str, &str)> {
        self.connection
            .as_ref()
            .map(|(host, token)| (host.as_str(), token.as_str()))
    }

    fn existing_mr<'a>(
        &'a self,
        host: &'a str,
        token: &'a str,
        repo_path: &'a str,
        branch: &'a str,
    ) -> GitlabFuture<'a, Result<Option<String>, GitlabError>> {
        Box::pin(async move {
            let path = existing_mr_path(repo_path, branch).map_err(|_| GitlabError::Malformed)?;
            let val = self.client.get_json(host, token, &path).await?;
            let items = val.as_array().ok_or(GitlabError::Malformed)?;
            Ok(items
                .first()
                .and_then(|item| item.get("web_url"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(scrub_credentials))
        })
    }

    fn create_mr<'a>(
        &'a self,
        token: &'a str,
        params: CreateMrParams<'a>,
    ) -> GitlabFuture<'a, Result<Option<String>, CreateMrError>> {
        Box::pin(async move {
            let mr = NewMergeRequest {
                repo_path: params.repo_path,
                source_branch: params.source_branch,
                target_branch: params.target_branch,
                title: params.title,
                description: params.description,
                draft: params.draft,
            };
            let url = self
                .client
                .create_merge_request(params.host, token, &mr)
                .await?;
            Ok(url.map(|u| scrub_credentials(&u)))
        })
    }
}

const PROTECTED_BRANCHES: &[&str] = &["main", "master", "develop", "trunk", "production"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostKind {
    Github,
    Gitlab,
}

impl HostKind {
    pub fn cli_name(self) -> Option<&'static str> {
        match self {
            Self::Github => Some("gh"),
            Self::Gitlab => None,
        }
    }

    pub fn request_noun(self) -> &'static str {
        match self {
            Self::Github => "pull request",
            Self::Gitlab => "merge request",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRemote {
    pub host_kind: HostKind,
    /// Lowercase host (with `:port` only if non-standard).
    pub host: String,
    /// Validated `owner/name` (GitHub) or `group[/sub...]/project` (GitLab).
    pub repo_path: String,
    /// `<host>/<repo_path>` passed to `--repo`.
    pub repo_spec: String,
    /// Remote URL with username, password, query, and fragment stripped.
    pub sanitized_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedRequest {
    pub project_id: i64,
    pub title: String,
    pub body: String,
    pub base: Option<String>,
    pub draft: bool,
}

/// Complete approval payload stored in `assistant_approvals.payload` and shown
/// to the owner. On approval, execution uses only these values plus the
/// re-checked repository state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestPayload {
    pub project_id: i64,
    pub project_name: String,
    pub host_kind: HostKind,
    pub repo_spec: String,
    pub remote: String,
    pub branch: String,
    pub head: String,
    pub base: String,
    pub default_branch: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
    pub commit_count: usize,
    pub commits: Vec<String>,
    pub changed_files: String,
    pub has_uncommitted_changes: bool,
}

/// Remove `user[:password]@` from URLs and SCP-style Git remotes in any text.
pub fn scrub_credentials(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(rel) = input[i..].find("://") {
            let scheme_end = i + rel;
            let mut scheme_start = scheme_end;
            while scheme_start > i {
                let b = bytes[scheme_start - 1];
                if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.') {
                    scheme_start -= 1;
                } else {
                    break;
                }
            }
            let has_scheme = scheme_start < scheme_end && bytes[scheme_start].is_ascii_alphabetic();
            if has_scheme {
                let auth_start = scheme_end + 3;
                let auth_end = input[auth_start..]
                    .find(|c: char| {
                        c.is_whitespace()
                            || matches!(c, '/' | '?' | '#' | '\'' | '"' | '>' | '<' | ')')
                    })
                    .map(|p| auth_start + p)
                    .unwrap_or(input.len());
                let authority = &input[auth_start..auth_end];
                out.push_str(&scrub_scp(&input[i..auth_start]));
                if let Some(at_pos) = authority.rfind('@') {
                    out.push_str(&authority[at_pos + 1..]);
                } else {
                    out.push_str(authority);
                }
                i = auth_end;
            } else {
                out.push_str(&scrub_scp(&input[i..scheme_end + 3]));
                i = scheme_end + 3;
            }
        } else {
            out.push_str(&scrub_scp(&input[i..]));
            break;
        }
    }
    out
}

fn scrub_scp(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut cursor = 0;
    while cursor < segment.len() {
        let rest = &segment[cursor..];
        let Some(at_rel) = rest.find('@') else {
            out.push_str(rest);
            break;
        };
        let prefix = &rest[..at_rel];
        let tok_start_rel = prefix
            .rfind(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '\'' | '"' | '<' | '>' | '(' | ')' | '[' | ']' | '/' | '='
                    )
            })
            .map(|p| p + rest[p..].chars().next().map_or(1, char::len_utf8))
            .unwrap_or(0);
        let tok_end_rel = tok_start_rel
            + rest[tok_start_rel..]
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '\'' | '"' | '<' | '>' | '(' | ')' | '[' | ']')
                })
                .unwrap_or(rest.len() - tok_start_rel);
        let tok = &rest[tok_start_rel..tok_end_rel];
        let matched_host_path = tok.rfind('@').and_then(|last_at| {
            let after_at = &tok[last_at + 1..];
            let (host, path) = after_at.split_once(':')?;
            (!host.is_empty() && !host.contains('/') && !path.is_empty()).then_some(after_at)
        });
        if let Some(host_and_path) = matched_host_path {
            out.push_str(&rest[..tok_start_rel]);
            out.push_str(host_and_path);
            cursor += tok_end_rel;
        } else {
            out.push_str(&rest[..at_rel + 1]);
            cursor += at_rel + 1;
        }
    }
    out
}

fn cut_chars(s: &str, max: usize) -> String {
    if let Some((idx, _)) = s.char_indices().nth(max) {
        let mut out = s[..idx].to_string();
        out.push('…');
        out
    } else {
        s.to_string()
    }
}

fn single_line(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len());
    let mut pending_space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if c.is_control() {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(c);
    }
    cut_chars(&out, max)
}

pub fn short_reason(stderr: &str, stdout: &str) -> String {
    let raw = if !stderr.trim().is_empty() {
        stderr
    } else {
        stdout
    };
    let cleaned = single_line(&scrub_credentials(raw), MAX_SHORT_REASON_CHARS);
    if cleaned.is_empty() {
        "command failed".to_string()
    } else {
        cleaned
    }
}

pub fn extract_url(stdout: &str, stderr: &str) -> Option<String> {
    for text in [stdout, stderr] {
        for word in text.split_whitespace() {
            let trimmed = word.trim_matches(|c: char| {
                matches!(
                    c,
                    '\'' | '"' | '<' | '>' | '(' | ')' | '[' | ']' | ',' | ';'
                )
            });
            if trimmed.starts_with("https://") && trimmed.len() > "https://".len() {
                return Some(scrub_credentials(trimmed));
            }
        }
    }
    None
}

fn normalize_host(authority_host: &str, scheme: &str) -> Option<String> {
    let host_lower = authority_host.to_ascii_lowercase();
    let normalized = match scheme {
        "https" => host_lower
            .strip_suffix(":443")
            .unwrap_or(&host_lower)
            .to_string(),
        "ssh" => host_lower
            .strip_suffix(":22")
            .unwrap_or(&host_lower)
            .to_string(),
        _ => return None,
    };
    if !valid_host(&normalized) {
        return None;
    }
    Some(normalized)
}

fn classify_host(host: &str, configured_gitlab_host: Option<&str>) -> Result<HostKind, String> {
    if host.eq_ignore_ascii_case("github.com") {
        return Ok(HostKind::Github);
    }
    if host.eq_ignore_ascii_case("gitlab.com") {
        return Ok(HostKind::Gitlab);
    }
    if configured_gitlab_host
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .is_some_and(|cfg| host.eq_ignore_ascii_case(cfg))
    {
        return Ok(HostKind::Gitlab);
    }
    Err(BAD_HOST_MSG.to_string())
}

fn validate_repo_path(host_kind: HostKind, raw_path: &str) -> Result<(String, bool), String> {
    let trimmed = raw_path.trim_start_matches('/').trim_end_matches('/');
    if trimmed.is_empty() || trimmed.contains('\\') {
        return Err(BAD_REMOTE_MSG.to_string());
    }
    let (without_suffix, had_git_suffix) = match trimmed.strip_suffix(".git") {
        Some(rest) => (rest, true),
        None => (trimmed, false),
    };
    let parsed = match host_kind {
        HostKind::Github => {
            let repo = code_host::parse_repo_name(without_suffix)
                .ok_or_else(|| BAD_REMOTE_MSG.to_string())?;
            if repo.owner.starts_with('-') || repo.name.starts_with('-') {
                return Err(BAD_REMOTE_MSG.to_string());
            }
            repo
        }
        HostKind::Gitlab => code_host::parse_project_path(without_suffix)
            .ok_or_else(|| BAD_REMOTE_MSG.to_string())?,
    };
    Ok((parsed.canonical, had_git_suffix))
}

/// Strictly parse an `origin` remote address. Allows only `https://`, `ssh://`,
/// and SCP-style SSH (`[user@]host:path`), strips any userinfo/query/fragment,
/// and allows only GitHub, GitLab, or the configured GitLab host.
pub fn parse_remote_url(
    raw: &str,
    configured_gitlab_host: Option<&str>,
) -> Result<ParsedRemote, String> {
    let url = raw.trim();
    if url.is_empty()
        || url.starts_with('-')
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BAD_REMOTE_MSG.to_string());
    }

    let (scheme, raw_host, raw_path) = if let Some((scheme_raw, rest)) = url.split_once("://") {
        let scheme = scheme_raw.to_ascii_lowercase();
        if scheme != "https" && scheme != "ssh" {
            return Err(BAD_REMOTE_MSG.to_string());
        }
        let (authority, path_part) = rest
            .split_once('/')
            .ok_or_else(|| BAD_REMOTE_MSG.to_string())?;
        if authority.is_empty() {
            return Err(BAD_REMOTE_MSG.to_string());
        }
        let host_part = match authority.rsplit_once('@') {
            Some((_, h)) => h,
            None => authority,
        };
        if host_part.is_empty() {
            return Err(BAD_REMOTE_MSG.to_string());
        }
        let path_no_qf = path_part
            .split_once(['?', '#'])
            .map(|(p, _)| p)
            .unwrap_or(path_part);
        (scheme, host_part, path_no_qf)
    } else if url.contains('\\') || url.starts_with('/') || url.starts_with('.') {
        return Err(BAD_REMOTE_MSG.to_string());
    } else {
        // SCP-style SSH: `[user@]host:path`.
        let (left, path_part) = url
            .split_once(':')
            .ok_or_else(|| BAD_REMOTE_MSG.to_string())?;
        if left.is_empty() || path_part.is_empty() {
            return Err(BAD_REMOTE_MSG.to_string());
        }
        let host_part = match left.rsplit_once('@') {
            Some((user, h)) => {
                if user.contains('/') || user.is_empty() {
                    return Err(BAD_REMOTE_MSG.to_string());
                }
                h
            }
            None => left,
        };
        // Reject Windows drive letters (e.g. `C:/repo`) and non-domain hosts.
        if host_part.len() < 3 || !host_part.contains('.') || host_part.contains('/') {
            return Err(BAD_REMOTE_MSG.to_string());
        }
        ("ssh".to_string(), host_part, path_part)
    };

    let host = normalize_host(raw_host, &scheme).ok_or_else(|| BAD_REMOTE_MSG.to_string())?;
    let host_kind = classify_host(&host, configured_gitlab_host)?;
    let (repo_path, had_git_suffix) = validate_repo_path(host_kind, raw_path)?;
    let suffix = if had_git_suffix { ".git" } else { "" };
    let repo_spec = format!("{host}/{repo_path}");
    let sanitized_url = format!("{scheme}://{host}/{repo_path}{suffix}");

    Ok(ParsedRemote {
        host_kind,
        host,
        repo_path,
        repo_spec,
        sanitized_url,
    })
}

pub fn is_protected_branch(branch: &str, default_branch: &str) -> bool {
    let b = branch.trim();
    let d = default_branch.trim();
    if !d.is_empty() && b.eq_ignore_ascii_case(d) {
        return true;
    }
    if PROTECTED_BRANCHES.iter().any(|p| b.eq_ignore_ascii_case(p)) {
        return true;
    }
    b.to_ascii_lowercase().starts_with("release/")
}

pub fn validate_ref_syntax(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_REF_BYTES
        || trimmed.starts_with('-')
        || trimmed.eq_ignore_ascii_case("HEAD")
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BAD_REF_MSG.to_string());
    }
    Ok(trimmed.to_string())
}

pub fn validate_title(raw: &str) -> Result<String, String> {
    if raw.contains('\n') || raw.contains('\r') {
        return Err("Title must be on one line.".to_string());
    }
    if raw.chars().any(char::is_control) {
        return Err("Title cannot contain control characters.".to_string());
    }
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > MAX_TITLE_CHARS {
        return Err("Title must be 1 to 200 characters.".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn validate_body(raw: &str) -> Result<String, String> {
    if raw
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(
            "Body cannot contain control characters except line breaks and tabs.".to_string(),
        );
    }
    if raw.chars().count() > MAX_BODY_CHARS {
        return Err("Body must be at most 20,000 characters.".to_string());
    }
    Ok(raw.to_string())
}

pub fn validate_request_args(args: &Value) -> Result<ValidatedRequest, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| INVALID_ARGS_MSG.to_string())?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "projectId" | "title" | "body" | "base" | "draft"
        ) {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    let project_id = obj
        .get("projectId")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .ok_or_else(|| "Invalid projectId.".to_string())?;
    let title_raw = obj
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS_MSG.to_string())?;
    let title = validate_title(title_raw)?;
    let body_raw = obj
        .get("body")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS_MSG.to_string())?;
    let body = validate_body(body_raw)?;
    let base = match obj.get("base") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let s = v.as_str().ok_or_else(|| INVALID_ARGS_MSG.to_string())?;
            Some(validate_ref_syntax(s)?)
        }
    };
    let draft = match obj.get("draft") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or_else(|| INVALID_ARGS_MSG.to_string())?,
    };
    Ok(ValidatedRequest {
        project_id,
        title,
        body,
        base,
        draft,
    })
}

fn is_full_commit_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validate the full stored approval payload synchronously.
pub fn validate_payload(args: &Value) -> Result<PullRequestPayload, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| INVALID_ARGS_MSG.to_string())?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "projectId"
                | "projectName"
                | "hostKind"
                | "repoSpec"
                | "remote"
                | "branch"
                | "head"
                | "base"
                | "defaultBranch"
                | "title"
                | "body"
                | "draft"
                | "commitCount"
                | "commits"
                | "changedFiles"
                | "hasUncommittedChanges"
        ) {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    let payload: PullRequestPayload =
        serde_json::from_value(args.clone()).map_err(|_| INVALID_ARGS_MSG.to_string())?;
    if payload.project_id <= 0 {
        return Err("Invalid projectId.".to_string());
    }
    validate_title(&payload.title)?;
    validate_body(&payload.body)?;
    validate_ref_syntax(&payload.branch)?;
    validate_ref_syntax(&payload.base)?;
    validate_ref_syntax(&payload.default_branch)?;
    if is_protected_branch(&payload.branch, &payload.default_branch) {
        return Err(PROTECTED_BRANCH_MSG.to_string());
    }
    if !is_full_commit_oid(&payload.head) {
        return Err("Invalid commit id.".to_string());
    }
    if payload.remote.is_empty()
        || payload.remote.starts_with('-')
        || payload
            .remote
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BAD_REMOTE_MSG.to_string());
    }
    if payload.repo_spec.is_empty()
        || payload.repo_spec.starts_with('-')
        || payload
            .repo_spec
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BAD_REMOTE_MSG.to_string());
    }
    if payload.commit_count == 0 {
        return Err(NO_COMMITS_AHEAD_MSG.to_string());
    }
    if payload.commits.len() > MAX_COMMITS_SHOWN {
        return Err(INVALID_ARGS_MSG.to_string());
    }
    if payload.changed_files.chars().count() > MAX_CHANGED_FILES_SUMMARY_CHARS + 16 {
        return Err(INVALID_ARGS_MSG.to_string());
    }
    Ok(payload)
}

fn git_cmd_args(rest: &[&str]) -> Vec<String> {
    let mut out = vec!["-c".to_string(), "core.fsmonitor=false".to_string()];
    out.extend(rest.iter().map(|s| (*s).to_string()));
    out
}

pub fn push_args(head: &str, branch: &str) -> Vec<String> {
    let refspec = format!("{head}:refs/heads/{branch}");
    vec![
        "-c".to_string(),
        "core.fsmonitor=false".to_string(),
        // The user's git settings must not add tags or submodules to the push.
        "-c".to_string(),
        "push.followTags=false".to_string(),
        "push".to_string(),
        "--recurse-submodules=no".to_string(),
        "origin".to_string(),
        refspec,
    ]
}

pub fn existing_pr_args(repo_spec: &str, branch: &str) -> Vec<String> {
    vec![
        "pr".to_string(),
        "list".to_string(),
        "--repo".to_string(),
        repo_spec.to_string(),
        "--head".to_string(),
        branch.to_string(),
        "--state".to_string(),
        "open".to_string(),
        "--json".to_string(),
        "url".to_string(),
        "--limit".to_string(),
        "1".to_string(),
    ]
}

pub fn create_pr_args(payload: &PullRequestPayload) -> Vec<String> {
    let mut args = vec![
        "pr".to_string(),
        "create".to_string(),
        "--repo".to_string(),
        payload.repo_spec.clone(),
        "--head".to_string(),
        payload.branch.clone(),
        "--base".to_string(),
        payload.base.clone(),
        "--title".to_string(),
        payload.title.clone(),
        "--body-file".to_string(),
        "-".to_string(),
    ];
    if payload.draft {
        args.push("--draft".to_string());
    }
    args
}

pub fn parse_existing_pr_url(stdout: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(stdout.trim()).ok()?;
    let items = parsed.as_array()?;
    let url = items.first()?.get("url")?.as_str()?.trim();
    (!url.is_empty()).then(|| scrub_credentials(url))
}

async fn run_git(
    runner: &dyn CommandRunner,
    git_bin: &Path,
    dir: &Path,
    args: &[&str],
) -> Result<CommandOutput, String> {
    let full = git_cmd_args(args);
    runner
        .run(git_bin, &full, dir, None, COMMAND_TIMEOUT)
        .await
        .map_err(|e| scrub_credentials(&e))
}

async fn check_ref_format(
    runner: &dyn CommandRunner,
    git_bin: &Path,
    dir: &Path,
    name: &str,
) -> Result<String, String> {
    let clean = validate_ref_syntax(name)?;
    let out = run_git(
        runner,
        git_bin,
        dir,
        &["check-ref-format", "--branch", &clean],
    )
    .await?;
    if !out.success() || out.stdout.trim() != clean {
        return Err(BAD_REF_MSG.to_string());
    }
    Ok(clean)
}

async fn read_current_branch(
    runner: &dyn CommandRunner,
    git_bin: &Path,
    dir: &Path,
) -> Result<String, String> {
    let out = run_git(runner, git_bin, dir, &["branch", "--show-current"]).await?;
    if !out.success() {
        return Err("Could not read the current branch.".to_string());
    }
    let branch = out.stdout.trim();
    if branch.is_empty() {
        return Err(DETACHED_HEAD_MSG.to_string());
    }
    check_ref_format(runner, git_bin, dir, branch).await
}

async fn read_head_oid(
    runner: &dyn CommandRunner,
    git_bin: &Path,
    dir: &Path,
) -> Result<String, String> {
    let out = run_git(runner, git_bin, dir, &["rev-parse", "--verify", "HEAD"]).await?;
    if !out.success() {
        return Err("Could not read HEAD commit.".to_string());
    }
    let oid = out.stdout.trim().to_ascii_lowercase();
    if !is_full_commit_oid(&oid) {
        return Err("Could not read HEAD commit.".to_string());
    }
    Ok(oid)
}

async fn read_remote(
    runner: &dyn CommandRunner,
    git_bin: &Path,
    dir: &Path,
    remote_parser: &(dyn Fn(&str) -> Result<ParsedRemote, String> + Sync),
) -> Result<ParsedRemote, String> {
    let out = run_git(runner, git_bin, dir, &["remote", "get-url", "origin"]).await?;
    // `git push` uses `pushurl` when set, and can have several.
    let push_out = run_git(
        runner,
        git_bin,
        dir,
        &["remote", "get-url", "--push", "--all", "origin"],
    )
    .await?;
    if !out.success() || !push_out.success() {
        return Err(BAD_REMOTE_MSG.to_string());
    }
    let mut push_urls = push_out.stdout.lines();
    let (Some(push_url), None) = (push_urls.next(), push_urls.next()) else {
        return Err(PUSH_ELSEWHERE_MSG.to_string());
    };
    let fetch = remote_parser(out.stdout.trim()).map_err(|e| scrub_credentials(&e))?;
    let push = remote_parser(push_url.trim()).map_err(|e| scrub_credentials(&e))?;
    if push.repo_spec != fetch.repo_spec || push.host_kind != fetch.host_kind {
        return Err(PUSH_ELSEWHERE_MSG.to_string());
    }
    Ok(push)
}

async fn read_default_branch(
    runner: &dyn CommandRunner,
    git_bin: &Path,
    dir: &Path,
) -> Result<String, String> {
    let out = run_git(
        runner,
        git_bin,
        dir,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )
    .await?;
    if !out.success() {
        return Err(UNKNOWN_DEFAULT_BRANCH_MSG.to_string());
    }
    let sym = out.stdout.trim();
    let branch = sym
        .strip_prefix("origin/")
        .ok_or_else(|| UNKNOWN_DEFAULT_BRANCH_MSG.to_string())?;
    check_ref_format(runner, git_bin, dir, branch)
        .await
        .map_err(|_| UNKNOWN_DEFAULT_BRANCH_MSG.to_string())
}

async fn resolve_base_ref(
    runner: &dyn CommandRunner,
    git_bin: &Path,
    dir: &Path,
    base: &str,
) -> Result<String, String> {
    let remote_ref = format!("refs/remotes/origin/{base}");
    let out = run_git(
        runner,
        git_bin,
        dir,
        &["rev-parse", "--verify", "--quiet", &remote_ref],
    )
    .await?;
    if out.success() {
        return Ok(remote_ref);
    }
    let local_ref = format!("refs/heads/{base}");
    let out = run_git(
        runner,
        git_bin,
        dir,
        &["rev-parse", "--verify", "--quiet", &local_ref],
    )
    .await?;
    if out.success() {
        return Ok(local_ref);
    }
    Err(BASE_NOT_FOUND_MSG.to_string())
}

fn cap_summary(text: &str) -> String {
    let scrubbed = scrub_credentials(text.trim_end());
    if let Some((idx, _)) = scrubbed.char_indices().nth(MAX_CHANGED_FILES_SUMMARY_CHARS) {
        let mut out = scrubbed[..idx].to_string();
        out.push_str("\n[cut]");
        out
    } else {
        scrubbed
    }
}

pub(crate) async fn prepare_payload_with(
    pool: &SqlitePool,
    args: &Value,
    runner: &dyn CommandRunner,
    find_git: impl Fn(&Path) -> Option<PathBuf> + Send + 'static,
    remote_parser: &(dyn Fn(&str) -> Result<ParsedRemote, String> + Sync),
) -> Result<PullRequestPayload, String> {
    let req = validate_request_args(args)?;
    let project = sessions::load_project(pool, req.project_id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| sessions::UNKNOWN_PROJECT_MSG.to_string())?;
    let raw_path = project.path.clone();
    let (dir, git_bin) = tokio::task::spawn_blocking(move || {
        let checked = projects::check(Path::new(&raw_path))?;
        let git_bin = find_git(&checked).ok_or_else(|| GIT_MISSING_MSG.to_string())?;
        Ok::<(PathBuf, PathBuf), String>((checked, git_bin))
    })
    .await
    .map_err(|_| "Internal error.".to_string())??;

    let branch = read_current_branch(runner, &git_bin, &dir).await?;
    let head = read_head_oid(runner, &git_bin, &dir).await?;
    let remote = read_remote(runner, &git_bin, &dir, remote_parser).await?;
    let default_branch = read_default_branch(runner, &git_bin, &dir).await?;

    if is_protected_branch(&branch, &default_branch) {
        return Err(PROTECTED_BRANCH_MSG.to_string());
    }

    let base = match req.base {
        Some(ref b) => check_ref_format(runner, &git_bin, &dir, b).await?,
        None => default_branch.clone(),
    };
    let compare_ref = resolve_base_ref(runner, &git_bin, &dir, &base).await?;
    let range_two_dot = format!("{compare_ref}..{head}");
    let range_three_dot = format!("{compare_ref}...{head}");

    let count_out = run_git(
        runner,
        &git_bin,
        &dir,
        &["rev-list", "--count", &range_two_dot],
    )
    .await?;
    if !count_out.success() {
        return Err("Could not compare branch with base.".to_string());
    }
    let commit_count: usize = count_out
        .stdout
        .trim()
        .parse()
        .map_err(|_| "Could not compare branch with base.".to_string())?;
    if commit_count == 0 {
        return Err(NO_COMMITS_AHEAD_MSG.to_string());
    }

    let log_out = run_git(
        runner,
        &git_bin,
        &dir,
        &["log", "--format=%s", "-n", "20", &range_two_dot],
    )
    .await?;
    let commits: Vec<String> = if log_out.success() {
        log_out
            .stdout
            .lines()
            .map(|l| single_line(&scrub_credentials(l), MAX_TITLE_CHARS))
            .filter(|l| !l.is_empty())
            .take(MAX_COMMITS_SHOWN)
            .collect()
    } else {
        Vec::new()
    };

    let diff_out = run_git(
        runner,
        &git_bin,
        &dir,
        &["diff", "--stat", &range_three_dot],
    )
    .await?;
    let changed_files = if diff_out.success() {
        cap_summary(&diff_out.stdout)
    } else {
        String::new()
    };

    let status_out = run_git(runner, &git_bin, &dir, &["status", "--porcelain=v1", "-z"]).await?;
    let has_uncommitted_changes =
        status_out.success() && sessions::parse_porcelain_z_count(&status_out.stdout) > 0;

    Ok(PullRequestPayload {
        project_id: project.id,
        project_name: project.name,
        host_kind: remote.host_kind,
        repo_spec: remote.repo_spec,
        remote: remote.sanitized_url,
        branch,
        head,
        base,
        default_branch,
        title: req.title,
        body: req.body,
        draft: req.draft,
        commit_count,
        commits,
        changed_files,
        has_uncommitted_changes,
    })
}

pub async fn prepare_payload(
    pool: &SqlitePool,
    args: &Value,
) -> Result<PullRequestPayload, String> {
    let configured_gitlab_host = gitlab_db::load_host(pool)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let runner = SystemRunner;
    prepare_payload_with(
        pool,
        args,
        &runner,
        |dir| sessions::find_binary("git", dir),
        &|raw| parse_remote_url(raw, configured_gitlab_host.as_deref()),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_open_pull_request_with(
    pool: &SqlitePool,
    args: &Value,
    git_runner: &dyn CommandRunner,
    cli_runner: &dyn CommandRunner,
    gitlab: &dyn GitlabMrClient,
    find_bin: impl Fn(&str, &Path) -> Option<PathBuf> + Send + 'static,
    remote_parser: &(dyn Fn(&str) -> Result<ParsedRemote, String> + Sync),
) -> Result<String, String> {
    let payload = validate_payload(args)?;
    // Verify GitLab is enabled, has a token, and matches the target host before
    // running any git command or pushing anything.
    let gitlab_target = match payload.host_kind {
        HostKind::Gitlab => {
            let (host, repo_path) = split_gitlab_repo_spec(&payload.repo_spec)?;
            let (connected_host, token) = match gitlab.connection() {
                Some((h, t)) if h.eq_ignore_ascii_case(host) => (h.to_string(), t.to_string()),
                _ => return Err(gitlab_not_connected_msg(host)),
            };
            Some((connected_host, repo_path, token))
        }
        HostKind::Github => None,
    };

    let project = sessions::load_project(pool, payload.project_id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| sessions::UNKNOWN_PROJECT_MSG.to_string())?;
    let raw_path = project.path.clone();
    let cli_name = payload.host_kind.cli_name();
    let (dir, git_bin, cli_bin) = tokio::task::spawn_blocking(move || {
        let checked = projects::check(Path::new(&raw_path))?;
        let git_bin = find_bin("git", &checked).ok_or_else(|| GIT_MISSING_MSG.to_string())?;
        let cli_bin = match cli_name {
            Some(name) => Some(
                find_bin(name, &checked)
                    .ok_or_else(|| format!("Could not find {name}. Install it first."))?,
            ),
            None => None,
        };
        Ok::<(PathBuf, PathBuf, Option<PathBuf>), String>((checked, git_bin, cli_bin))
    })
    .await
    .map_err(|_| "Internal error.".to_string())??;

    // Re-check branch, HEAD, remote, default branch, and base before touching anything remote.
    let current_branch = read_current_branch(git_runner, &git_bin, &dir)
        .await
        .map_err(|_| BRANCH_CHANGED_MSG.to_string())?;
    let current_head = read_head_oid(git_runner, &git_bin, &dir)
        .await
        .map_err(|_| BRANCH_CHANGED_MSG.to_string())?;
    let current_remote = read_remote(git_runner, &git_bin, &dir, remote_parser)
        .await
        .map_err(|_| BRANCH_CHANGED_MSG.to_string())?;
    let current_default = read_default_branch(git_runner, &git_bin, &dir)
        .await
        .map_err(|_| BRANCH_CHANGED_MSG.to_string())?;

    if current_branch != payload.branch
        || current_head != payload.head
        || current_remote.sanitized_url != payload.remote
        || current_remote.repo_spec != payload.repo_spec
        || current_remote.host_kind != payload.host_kind
        || current_default != payload.default_branch
    {
        return Err(BRANCH_CHANGED_MSG.to_string());
    }

    check_ref_format(git_runner, &git_bin, &dir, &payload.branch).await?;
    check_ref_format(git_runner, &git_bin, &dir, &payload.base).await?;
    if is_protected_branch(&payload.branch, &current_default) {
        return Err(PROTECTED_BRANCH_MSG.to_string());
    }
    resolve_base_ref(git_runner, &git_bin, &dir, &payload.base)
        .await
        .map_err(|_| BRANCH_CHANGED_MSG.to_string())?;

    // Check for an already-open PR/MR before pushing.
    if let Some((ref connected_host, repo_path, ref token)) = gitlab_target {
        match gitlab
            .existing_mr(connected_host, token, repo_path, &payload.branch)
            .await
        {
            Ok(Some(existing_url)) => {
                return Ok(format!(
                    "Merge request already open: {}",
                    scrub_credentials(&existing_url)
                ));
            }
            Ok(None) => {}
            Err(e) => {
                return Err(format!("Could not check existing merge requests: {e}"));
            }
        }
    } else {
        let gh_bin = cli_bin
            .as_deref()
            .ok_or_else(|| "Could not find gh. Install it first.".to_string())?;
        let list_args = existing_pr_args(&payload.repo_spec, &payload.branch);
        let list_out = cli_runner
            .run(gh_bin, &list_args, &dir, None, COMMAND_TIMEOUT)
            .await
            .map_err(|e| {
                format!(
                    "Could not check existing pull requests: {}",
                    scrub_credentials(&e)
                )
            })?;
        if !list_out.success() {
            return Err(format!(
                "Could not check existing pull requests: {}",
                short_reason(&list_out.stderr, &list_out.stdout)
            ));
        }
        if let Some(existing_url) = parse_existing_pr_url(&list_out.stdout) {
            return Ok(format!("Pull request already open: {existing_url}"));
        }
    }

    // Push exact HEAD commit to refs/heads/<branch>. Never force, tags, delete, or --no-verify.
    let push_argv = push_args(&payload.head, &payload.branch);
    let push_out = git_runner
        .run(&git_bin, &push_argv, &dir, None, COMMAND_TIMEOUT)
        .await
        .map_err(|e| format!("Push failed: {}", scrub_credentials(&e)))?;
    if !push_out.success() {
        return Err(format!(
            "Push failed: {}",
            short_reason(&push_out.stderr, &push_out.stdout)
        ));
    }

    // Open PR/MR using only values from the approved payload.
    if let Some((ref connected_host, repo_path, ref token)) = gitlab_target {
        let params = CreateMrParams {
            host: connected_host,
            repo_path,
            source_branch: &payload.branch,
            target_branch: &payload.base,
            title: &payload.title,
            description: &payload.body,
            draft: payload.draft,
        };
        match gitlab.create_mr(token, params).await {
            Ok(Some(url)) => Ok(format!(
                "Pushed {} and opened {}",
                payload.branch,
                scrub_credentials(&url)
            )),
            Ok(None) => Ok(format!(
                "Pushed {} and opened the merge request.",
                payload.branch
            )),
            Err(CreateMrError::Forbidden) => Err(format!(
                "Pushed {}, but opening the merge request failed: {GITLAB_SCOPE_MSG}",
                payload.branch
            )),
            Err(CreateMrError::Other(e)) => Err(format!(
                "Pushed {}, but opening the merge request failed: {e}",
                payload.branch
            )),
        }
    } else {
        let gh_bin = cli_bin
            .as_deref()
            .ok_or_else(|| "Could not find gh. Install it first.".to_string())?;
        let create_argv = create_pr_args(&payload);
        let create_res = cli_runner
            .run(
                gh_bin,
                &create_argv,
                &dir,
                Some(payload.body.as_str()),
                COMMAND_TIMEOUT,
            )
            .await;
        match create_res {
            Ok(out) if out.success() => {
                if let Some(url) = extract_url(&out.stdout, &out.stderr) {
                    Ok(format!("Pushed {} and opened {url}", payload.branch))
                } else {
                    Ok(format!(
                        "Pushed {} and opened the {}.",
                        payload.branch,
                        payload.host_kind.request_noun()
                    ))
                }
            }
            Ok(out) => Err(format!(
                "Pushed {}, but opening the pull request failed: {}",
                payload.branch,
                short_reason(&out.stderr, &out.stdout)
            )),
            Err(e) => Err(format!(
                "Pushed {}, but opening the pull request failed: {}",
                payload.branch,
                single_line(&scrub_credentials(&e), MAX_SHORT_REASON_CHARS)
            )),
        }
    }
}

pub async fn run_open_pull_request(
    pool: &SqlitePool,
    args: &Value,
    gitlab: &dyn GitlabMrClient,
) -> Result<String, String> {
    let configured_gitlab_host = gitlab_db::load_host(pool)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let runner = SystemRunner;
    run_open_pull_request_with(
        pool,
        args,
        &runner,
        &runner,
        gitlab,
        sessions::find_binary,
        &|raw| parse_remote_url(raw, configured_gitlab_host.as_deref()),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::{approvals, store};
    use crate::local_docs;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::fs;
    use std::sync::Mutex;

    #[derive(Debug, Clone)]
    struct RecordedCall {
        program: PathBuf,
        args: Vec<String>,
        dir: PathBuf,
        stdin: Option<String>,
        timeout: Duration,
    }

    struct FakeCliRunner {
        responses: Mutex<VecDeque<Result<CommandOutput, String>>>,
        calls: Mutex<Vec<RecordedCall>>,
    }

    impl FakeCliRunner {
        fn new(responses: Vec<Result<CommandOutput, String>>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(responses)),
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl CommandRunner for FakeCliRunner {
        fn run<'a>(
            &'a self,
            program: &'a Path,
            args: &'a [String],
            dir: &'a Path,
            stdin: Option<&'a str>,
            timeout: Duration,
        ) -> sessions::RunFuture<'a> {
            self.calls.lock().unwrap().push(RecordedCall {
                program: program.to_path_buf(),
                args: args.to_vec(),
                dir: dir.to_path_buf(),
                stdin: stdin.map(str::to_string),
                timeout,
            });
            let resp = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected CLI call");
            Box::pin(async move { resp })
        }
    }

    fn ok_out(stdout: &str) -> Result<CommandOutput, String> {
        Ok(CommandOutput {
            status: Some(0),
            stdout: stdout.to_string(),
            stderr: String::new(),
        })
    }

    fn err_out(status: i32, stderr: &str) -> Result<CommandOutput, String> {
        Ok(CommandOutput {
            status: Some(status),
            stdout: String::new(),
            stderr: stderr.to_string(),
        })
    }

    fn canon_plain(p: &Path) -> PathBuf {
        let c = fs::canonicalize(p).unwrap();
        PathBuf::from(local_docs::plain_path(&c).unwrap())
    }

    async fn temp_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn real_git() -> PathBuf {
        sessions::find_binary("git", Path::new(".")).expect("git must be installed for tests")
    }

    fn git_sync(dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new(real_git())
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    struct TempRepo {
        _tmp: tempfile::TempDir,
        bare: PathBuf,
        work: PathBuf,
    }

    fn setup_repo(default_branch: &str, feature_branch: &str) -> TempRepo {
        let tmp = tempfile::tempdir().unwrap();
        let root = canon_plain(tmp.path());
        let bare = root.join("origin.git");
        let work = root.join("work");
        fs::create_dir_all(&bare).unwrap();
        fs::create_dir_all(&work).unwrap();

        git_sync(&bare, &["init", "--bare"]);
        git_sync(
            &bare,
            &[
                "symbolic-ref",
                "HEAD",
                &format!("refs/heads/{default_branch}"),
            ],
        );

        git_sync(&work, &["init"]);
        git_sync(&work, &["config", "user.name", "Test"]);
        git_sync(&work, &["config", "user.email", "test@example.com"]);
        git_sync(&work, &["config", "commit.gpgsign", "false"]);
        git_sync(&work, &["config", "core.autocrlf", "false"]);
        git_sync(
            &work,
            &[
                "symbolic-ref",
                "HEAD",
                &format!("refs/heads/{default_branch}"),
            ],
        );

        fs::write(work.join("README.md"), "hello\n").unwrap();
        git_sync(&work, &["add", "README.md"]);
        git_sync(&work, &["commit", "-m", "initial"]);

        git_sync(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git_sync(&work, &["push", "-u", "origin", default_branch]);
        git_sync(
            &work,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                &format!("refs/remotes/origin/{default_branch}"),
            ],
        );

        if feature_branch != default_branch {
            git_sync(&work, &["checkout", "-b", feature_branch]);
        }
        TempRepo {
            _tmp: tmp,
            bare,
            work,
        }
    }

    fn commit_file(work: &Path, name: &str, content: &str, msg: &str) -> String {
        let path = work.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, content).unwrap();
        git_sync(work, &["add", name]);
        git_sync(work, &["commit", "-m", msg]);
        git_sync(work, &["rev-parse", "HEAD"])
    }

    fn local_github_remote(
        expected_bare: &Path,
    ) -> impl Fn(&str) -> Result<ParsedRemote, String> + Sync {
        let expected = expected_bare.to_path_buf();
        move |raw: &str| {
            assert_eq!(Path::new(raw), expected.as_path());
            Ok(ParsedRemote {
                host_kind: HostKind::Github,
                host: "github.com".to_string(),
                repo_path: "acme/app".to_string(),
                repo_spec: "github.com/acme/app".to_string(),
                sanitized_url: "https://github.com/acme/app.git".to_string(),
            })
        }
    }

    fn local_gitlab_remote(
        expected_bare: &Path,
    ) -> impl Fn(&str) -> Result<ParsedRemote, String> + Sync {
        let expected = expected_bare.to_path_buf();
        move |raw: &str| {
            assert_eq!(Path::new(raw), expected.as_path());
            Ok(ParsedRemote {
                host_kind: HostKind::Gitlab,
                host: "gitlab.com".to_string(),
                repo_path: "acme/platform/app".to_string(),
                repo_spec: "gitlab.com/acme/platform/app".to_string(),
                sanitized_url: "https://gitlab.com/acme/platform/app.git".to_string(),
            })
        }
    }

    fn test_find_git(_: &Path) -> Option<PathBuf> {
        Some(real_git())
    }

    struct FakeGitlabMrClient {
        conn: Option<(String, String)>,
        existing: Mutex<Option<Result<Option<String>, GitlabError>>>,
        create: Mutex<Option<Result<Option<String>, CreateMrError>>>,
        existing_calls: Mutex<Vec<(String, String, String)>>,
        create_calls: Mutex<Vec<(String, String, String, String, String, bool)>>,
    }

    impl FakeGitlabMrClient {
        fn disconnected() -> Self {
            Self {
                conn: None,
                existing: Mutex::new(None),
                create: Mutex::new(None),
                existing_calls: Mutex::new(Vec::new()),
                create_calls: Mutex::new(Vec::new()),
            }
        }

        fn connected(
            host: &str,
            token: &str,
            existing: Result<Option<String>, GitlabError>,
            create: Option<Result<Option<String>, CreateMrError>>,
        ) -> Self {
            Self {
                conn: Some((host.to_string(), token.to_string())),
                existing: Mutex::new(Some(existing)),
                create: Mutex::new(create),
                existing_calls: Mutex::new(Vec::new()),
                create_calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl GitlabMrClient for FakeGitlabMrClient {
        fn connection(&self) -> Option<(&str, &str)> {
            self.conn.as_ref().map(|(h, t)| (h.as_str(), t.as_str()))
        }

        fn existing_mr<'a>(
            &'a self,
            host: &'a str,
            _token: &'a str,
            repo_path: &'a str,
            branch: &'a str,
        ) -> GitlabFuture<'a, Result<Option<String>, GitlabError>> {
            self.existing_calls.lock().unwrap().push((
                host.to_string(),
                repo_path.to_string(),
                branch.to_string(),
            ));
            let resp = self
                .existing
                .lock()
                .unwrap()
                .take()
                .expect("unexpected existing_mr call");
            Box::pin(async move { resp })
        }

        fn create_mr<'a>(
            &'a self,
            _token: &'a str,
            params: CreateMrParams<'a>,
        ) -> GitlabFuture<'a, Result<Option<String>, CreateMrError>> {
            self.create_calls.lock().unwrap().push((
                params.host.to_string(),
                params.repo_path.to_string(),
                params.source_branch.to_string(),
                params.target_branch.to_string(),
                params.title.to_string(),
                params.draft,
            ));
            let resp = self
                .create
                .lock()
                .unwrap()
                .take()
                .expect("unexpected create_mr call");
            Box::pin(async move { resp })
        }
    }

    fn fake_bin(name: &str, _dir: &Path) -> Option<PathBuf> {
        match name {
            "git" => Some(real_git()),
            "gh" => Some(PathBuf::from(if cfg!(windows) {
                r"C:\Program Files\GitHub CLI\gh.exe"
            } else {
                "/usr/local/bin/gh"
            })),
            _ => None,
        }
    }

    #[test]
    fn remote_parser_allows_only_https_or_ssh_github_and_gitlab_and_strips_credentials() {
        let gh = parse_remote_url("https://alice:s3cr3t@github.com/acme/app.git", None).unwrap();
        assert_eq!(gh.host_kind, HostKind::Github);
        assert_eq!(gh.host, "github.com");
        assert_eq!(gh.repo_path, "acme/app");
        assert_eq!(gh.repo_spec, "github.com/acme/app");
        assert_eq!(gh.sanitized_url, "https://github.com/acme/app.git");

        let gh_token =
            parse_remote_url("https://ghp_secret@github.com:443/acme/app?token=abc", None).unwrap();
        assert_eq!(gh_token.sanitized_url, "https://github.com/acme/app");

        let gh_scp = parse_remote_url("git@github.com:acme/app.git", None).unwrap();
        assert_eq!(gh_scp.host_kind, HostKind::Github);
        assert_eq!(gh_scp.sanitized_url, "ssh://github.com/acme/app.git");

        let gl =
            parse_remote_url("ssh://git:pw@gitlab.com:22/acme/platform/api.git", None).unwrap();
        assert_eq!(gl.host_kind, HostKind::Gitlab);
        assert_eq!(gl.repo_spec, "gitlab.com/acme/platform/api");
        assert_eq!(gl.sanitized_url, "ssh://gitlab.com/acme/platform/api.git");

        let self_gl = parse_remote_url(
            "https://user:pass@gitlab.corp.local/team/sub/service.git",
            Some("gitlab.corp.local"),
        )
        .unwrap();
        assert_eq!(self_gl.host_kind, HostKind::Gitlab);
        assert_eq!(self_gl.repo_spec, "gitlab.corp.local/team/sub/service");
        assert_eq!(
            self_gl.sanitized_url,
            "https://gitlab.corp.local/team/sub/service.git"
        );

        for bad_scheme in [
            "",
            "http://github.com/acme/app.git",
            "git://github.com/acme/app.git",
            "file:///tmp/origin.git",
            "/tmp/origin.git",
            "./origin.git",
            r"C:\repos\origin.git",
            "C:/repos/origin.git",
            "-oProxyCommand=bad",
            "https://github.com/acme/../app.git",
            "https://github.com/-acme/app.git",
            "https://github.com/acme/app/extra.git",
        ] {
            assert_eq!(
                parse_remote_url(bad_scheme, None).unwrap_err(),
                BAD_REMOTE_MSG,
                "{bad_scheme:?}"
            );
        }

        for bad_host in [
            "https://bitbucket.org/acme/app.git",
            "https://evil.example/acme/app.git",
            "https://github.com:8443/acme/app.git",
            "git@gitlab.corp.local:acme/app.git",
        ] {
            assert_eq!(
                parse_remote_url(bad_host, None).unwrap_err(),
                BAD_HOST_MSG,
                "{bad_host:?}"
            );
        }
    }

    #[test]
    fn scrub_credentials_removes_userinfo_from_urls_and_scp_and_preserves_pr_urls() {
        assert_eq!(
            scrub_credentials("fatal: auth failed for 'https://alice:s3cr3t@github.com/a/b.git/'"),
            "fatal: auth failed for 'https://github.com/a/b.git/'"
        );
        assert_eq!(
            scrub_credentials("https://user:p@ss@github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(
            scrub_credentials("ssh://git:pw@gitlab.com:22/g/p.git"),
            "ssh://gitlab.com:22/g/p.git"
        );
        assert_eq!(
            scrub_credentials("error reading 'git@github.com:acme/app.git'"),
            "error reading 'github.com:acme/app.git'"
        );
        assert_eq!(
            scrub_credentials("error reading user:p@ss@gitlab.com:g/p.git"),
            "error reading gitlab.com:g/p.git"
        );
        assert_eq!(
            scrub_credentials("https://github.com/acme/app/pull/42"),
            "https://github.com/acme/app/pull/42"
        );
        assert_eq!(
            scrub_credentials("contact alice@example.com for help"),
            "contact alice@example.com for help"
        );
    }

    #[test]
    fn request_validation_checks_title_body_base_draft_and_unknown_fields() {
        let ok = validate_request_args(&json!({
            "projectId": 1,
            "title": "Fix login bug",
            "body": "line 1\nline 2\t- bullet",
            "base": "main",
            "draft": true,
        }))
        .unwrap();
        assert_eq!(ok.title, "Fix login bug");
        assert!(ok.draft);

        assert!(
            validate_request_args(&json!({ "projectId": 1, "title": "", "body": "" })).is_err()
        );
        assert!(
            validate_request_args(&json!({ "projectId": 1, "title": "a\nb", "body": "" })).is_err()
        );
        assert!(
            validate_request_args(&json!({ "projectId": 1, "title": "a\rb", "body": "" })).is_err()
        );
        assert!(validate_request_args(
            &json!({ "projectId": 1, "title": "a".repeat(201), "body": "" })
        )
        .is_err());
        assert!(validate_request_args(
            &json!({ "projectId": 1, "title": "a".repeat(200), "body": "b".repeat(20_000) })
        )
        .is_ok());
        assert!(validate_request_args(
            &json!({ "projectId": 1, "title": "ok", "body": "b".repeat(20_001) })
        )
        .is_err());
        assert!(validate_request_args(
            &json!({ "projectId": 1, "title": "ok", "body": "", "base": "-bad" })
        )
        .is_err());
        assert!(validate_request_args(
            &json!({ "projectId": 1, "title": "ok", "body": "", "base": "HEAD" })
        )
        .is_err());
        assert!(validate_request_args(
            &json!({ "projectId": 1, "title": "ok", "body": "", "extra": 1 })
        )
        .is_err());
    }

    #[tokio::test]
    async fn refuses_detached_head_protected_branches_unknown_default_and_no_commits_ahead() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("canary", "feat/work");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        let runner = SystemRunner;
        let remote = local_github_remote(&repo.bare);
        let args = json!({ "projectId": proj.id, "title": "Ship it", "body": "details" });

        // No commits ahead of base.
        assert_eq!(
            prepare_payload_with(&pool, &args, &runner, test_find_git, &remote)
                .await
                .unwrap_err(),
            NO_COMMITS_AHEAD_MSG
        );

        // Protected branch: remote's own default branch (`canary`).
        git_sync(&repo.work, &["checkout", "canary"]);
        assert_eq!(
            prepare_payload_with(&pool, &args, &runner, test_find_git, &remote)
                .await
                .unwrap_err(),
            PROTECTED_BRANCH_MSG
        );

        // All named protected branches including release/*.
        for protected in [
            "main",
            "master",
            "develop",
            "trunk",
            "production",
            "release/1.2",
            "RELEASE/2.0",
        ] {
            git_sync(&repo.work, &["checkout", "-B", protected]);
            commit_file(&repo.work, "f.txt", protected, "commit");
            assert_eq!(
                prepare_payload_with(&pool, &args, &runner, test_find_git, &remote)
                    .await
                    .unwrap_err(),
                PROTECTED_BRANCH_MSG,
                "branch {protected}"
            );
        }

        // Detached HEAD.
        git_sync(&repo.work, &["checkout", "--detach", "HEAD"]);
        assert_eq!(
            prepare_payload_with(&pool, &args, &runner, test_find_git, &remote)
                .await
                .unwrap_err(),
            DETACHED_HEAD_MSG
        );

        // Unknown default branch.
        git_sync(&repo.work, &["checkout", "feat/work"]);
        commit_file(&repo.work, "feat.txt", "1\n", "feature commit");
        git_sync(
            &repo.work,
            &["symbolic-ref", "-d", "refs/remotes/origin/HEAD"],
        );
        assert_eq!(
            prepare_payload_with(&pool, &args, &runner, test_find_git, &remote)
                .await
                .unwrap_err(),
            UNKNOWN_DEFAULT_BRANCH_MSG
        );

        // Restore default branch, test bad base ref.
        git_sync(
            &repo.work,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/canary",
            ],
        );
        for bad_base in ["-main", "bad..base", "bad.lock", "bad@{1}"] {
            let bad_args = json!({
                "projectId": proj.id,
                "title": "Ship it",
                "body": "",
                "base": bad_base,
            });
            assert_eq!(
                prepare_payload_with(&pool, &bad_args, &runner, test_find_git, &remote)
                    .await
                    .unwrap_err(),
                BAD_REF_MSG,
                "base {bad_base:?}"
            );
        }
    }

    #[tokio::test]
    async fn prepares_payload_with_20_commits_summary_and_uncommitted_warning() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/many");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        let mut last_sha = String::new();
        for i in 1..=25 {
            last_sha = commit_file(
                &repo.work,
                &format!("f{i}.txt"),
                &format!("line {i}\n"),
                &format!("commit {i} https://user:pw@github.com/a/b.git"),
            );
        }
        fs::write(repo.work.join("dirty.txt"), "uncommitted\n").unwrap();

        let runner = SystemRunner;
        let remote = local_github_remote(&repo.bare);
        let payload = prepare_payload_with(
            &pool,
            &json!({
                "projectId": proj.id,
                "title": "Big feature",
                "body": "Body text",
                "draft": true,
            }),
            &runner,
            test_find_git,
            &remote,
        )
        .await
        .unwrap();

        assert_eq!(payload.branch, "feat/many");
        assert_eq!(payload.head, last_sha);
        assert_eq!(payload.base, "main");
        assert_eq!(payload.remote, "https://github.com/acme/app.git");
        assert_eq!(payload.commit_count, 25);
        assert_eq!(payload.commits.len(), 20);
        assert!(payload.commits.iter().all(|c| !c.contains("user:pw")));
        assert!(payload.changed_files.contains("25 files changed"));
        assert!(payload.has_uncommitted_changes);

        let payload_val = serde_json::to_value(&payload).unwrap();
        let summary = approvals::summarize("open_pull_request", &payload_val).unwrap();
        assert!(
            summary.contains("uncommitted changes are not included"),
            "{summary}"
        );
    }

    #[tokio::test]
    async fn refuses_when_head_or_branch_changes_after_approval() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/check");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        commit_file(&repo.work, "a.txt", "one\n", "first change");

        let runner = SystemRunner;
        let remote = local_github_remote(&repo.bare);
        let payload = prepare_payload_with(
            &pool,
            &json!({
                "projectId": proj.id,
                "title": "Check drift",
                "body": "body",
            }),
            &runner,
            test_find_git,
            &remote,
        )
        .await
        .unwrap();
        let payload_val = serde_json::to_value(&payload).unwrap();

        // Advance HEAD after proposal.
        commit_file(&repo.work, "b.txt", "two\n", "extra change");
        let cli = FakeCliRunner::new(vec![]);
        let gitlab = FakeGitlabMrClient::disconnected();
        let err = run_open_pull_request_with(
            &pool,
            &payload_val,
            &runner,
            &cli,
            &gitlab,
            fake_bin,
            &remote,
        )
        .await
        .unwrap_err();
        assert_eq!(err, BRANCH_CHANGED_MSG);
        assert!(cli.calls.lock().unwrap().is_empty());

        // Remote branch must not exist (nothing was pushed).
        let refs = git_sync(&repo.bare, &["show-ref"]);
        assert!(!refs.contains("feat/check"), "{refs}");
    }

    #[tokio::test]
    async fn refuses_when_origin_pushes_to_another_address() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/elsewhere");
        let other = repo.bare.with_file_name("other.git");
        fs::create_dir_all(&other).unwrap();
        git_sync(&other, &["init", "--bare"]);
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        commit_file(&repo.work, "a.txt", "one\n", "first change");

        let runner = SystemRunner;
        let bare = repo.bare.clone();
        let remote = move |raw: &str| {
            let name = if Path::new(raw) == bare {
                "app"
            } else {
                "other"
            };
            parse_remote_url(&format!("https://github.com/acme/{name}.git"), None)
        };
        let args = json!({ "projectId": proj.id, "title": "Elsewhere", "body": "" });
        let payload = prepare_payload_with(&pool, &args, &runner, test_find_git, &remote)
            .await
            .unwrap();

        // The push address changes after the proposal.
        let other_url = other.to_str().unwrap();
        git_sync(&repo.work, &["config", "remote.origin.pushurl", other_url]);
        let cli = FakeCliRunner::new(vec![]);
        let gitlab = FakeGitlabMrClient::disconnected();
        let value = serde_json::to_value(&payload).unwrap();
        let err =
            run_open_pull_request_with(&pool, &value, &runner, &cli, &gitlab, fake_bin, &remote)
                .await
                .unwrap_err();
        assert_eq!(err, BRANCH_CHANGED_MSG);
        let err = prepare_payload_with(&pool, &args, &runner, test_find_git, &remote)
            .await
            .unwrap_err();
        assert_eq!(err, PUSH_ELSEWHERE_MSG);

        // A second push address is refused too.
        let own = repo.bare.to_str().unwrap();
        git_sync(&repo.work, &["config", "remote.origin.pushurl", own]);
        git_sync(
            &repo.work,
            &["config", "--add", "remote.origin.pushurl", other_url],
        );
        let err = prepare_payload_with(&pool, &args, &runner, test_find_git, &remote)
            .await
            .unwrap_err();
        assert_eq!(err, PUSH_ELSEWHERE_MSG);
        assert!(!git_sync(&repo.bare, &["show-ref"]).contains("feat/elsewhere"));
    }

    #[tokio::test]
    async fn returns_existing_open_pr_without_pushing_or_creating() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/existing");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        commit_file(&repo.work, "a.txt", "one\n", "existing work");

        let runner = SystemRunner;
        let remote = local_github_remote(&repo.bare);
        let payload = prepare_payload_with(
            &pool,
            &json!({
                "projectId": proj.id,
                "title": "Existing PR",
                "body": "body",
            }),
            &runner,
            test_find_git,
            &remote,
        )
        .await
        .unwrap();
        let payload_val = serde_json::to_value(&payload).unwrap();

        let cli = FakeCliRunner::new(vec![ok_out(
            r#"[{"url":"https://github.com/acme/app/pull/77"}]"#,
        )]);
        let gitlab = FakeGitlabMrClient::disconnected();
        let msg = run_open_pull_request_with(
            &pool,
            &payload_val,
            &runner,
            &cli,
            &gitlab,
            fake_bin,
            &remote,
        )
        .await
        .unwrap();
        assert_eq!(
            msg,
            "Pull request already open: https://github.com/acme/app/pull/77"
        );
        let calls = cli.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].args,
            vec![
                "pr",
                "list",
                "--repo",
                "github.com/acme/app",
                "--head",
                "feat/existing",
                "--state",
                "open",
                "--json",
                "url",
                "--limit",
                "1",
            ]
        );
        let refs = git_sync(&repo.bare, &["show-ref"]);
        assert!(!refs.contains("feat/existing"), "{refs}");
    }

    #[tokio::test]
    async fn pushes_exact_head_and_passes_exact_gh_args_and_stdin_body() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/gh");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        let sha = commit_file(&repo.work, "a.txt", "one\n", "feat commit");
        git_sync(&repo.work, &["config", "push.followTags", "true"]);
        git_sync(&repo.work, &["tag", "-a", "v9", "-m", "tag"]);

        let runner = SystemRunner;
        let remote = local_github_remote(&repo.bare);
        let body = "Line 1\n- bullet\n\nDetails";
        let payload = prepare_payload_with(
            &pool,
            &json!({
                "projectId": proj.id,
                "title": "Add feat",
                "body": body,
                "draft": true,
            }),
            &runner,
            test_find_git,
            &remote,
        )
        .await
        .unwrap();
        let payload_val = serde_json::to_value(&payload).unwrap();

        let cli = FakeCliRunner::new(vec![
            ok_out("[]"),
            ok_out("https://github.com/acme/app/pull/99\n"),
        ]);
        let gitlab = FakeGitlabMrClient::disconnected();
        let msg = run_open_pull_request_with(
            &pool,
            &payload_val,
            &runner,
            &cli,
            &gitlab,
            fake_bin,
            &remote,
        )
        .await
        .unwrap();
        assert_eq!(
            msg,
            "Pushed feat/gh and opened https://github.com/acme/app/pull/99"
        );

        let bare_sha = git_sync(&repo.bare, &["rev-parse", "refs/heads/feat/gh"]);
        assert_eq!(bare_sha, sha);
        assert!(!git_sync(&repo.bare, &["show-ref"]).contains("refs/tags/"));

        let calls = cli.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].timeout, COMMAND_TIMEOUT);
        assert_eq!(calls[1].stdin.as_deref(), Some(body));
        assert_eq!(
            calls[1].args,
            vec![
                "pr",
                "create",
                "--repo",
                "github.com/acme/app",
                "--head",
                "feat/gh",
                "--base",
                "main",
                "--title",
                "Add feat",
                "--body-file",
                "-",
                "--draft",
            ]
        );
    }

    #[tokio::test]
    async fn pushes_exact_head_and_opens_gitlab_mr_via_api() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/gl");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        let sha = commit_file(&repo.work, "a.txt", "one\n", "gitlab commit");

        let runner = SystemRunner;
        let remote = local_gitlab_remote(&repo.bare);
        let secret = "glpat-super-secret-token";
        let payload = prepare_payload_with(
            &pool,
            &json!({
                "projectId": proj.id,
                "title": "Add MR",
                "body": "MR description",
                "draft": true,
            }),
            &runner,
            test_find_git,
            &remote,
        )
        .await
        .unwrap();
        let payload_val = serde_json::to_value(&payload).unwrap();
        assert!(!payload_val.to_string().contains(secret));

        let cli = FakeCliRunner::new(vec![]);
        let gitlab = FakeGitlabMrClient::connected(
            "GITLAB.COM",
            secret,
            Ok(None),
            Some(Ok(Some(
                "https://gitlab.com/acme/platform/app/-/merge_requests/12".to_string(),
            ))),
        );
        let msg = run_open_pull_request_with(
            &pool,
            &payload_val,
            &runner,
            &cli,
            &gitlab,
            fake_bin,
            &remote,
        )
        .await
        .unwrap();
        assert_eq!(
            msg,
            "Pushed feat/gl and opened https://gitlab.com/acme/platform/app/-/merge_requests/12"
        );
        assert!(!msg.contains(secret));
        assert!(cli.calls.lock().unwrap().is_empty());

        let bare_sha = git_sync(&repo.bare, &["rev-parse", "refs/heads/feat/gl"]);
        assert_eq!(bare_sha, sha);

        let create_calls = gitlab.create_calls.lock().unwrap();
        assert_eq!(create_calls.len(), 1);
        assert_eq!(create_calls[0].1, "acme/platform/app");
        assert_eq!(create_calls[0].2, "feat/gl");
        assert_eq!(create_calls[0].3, "main");
        assert_eq!(create_calls[0].4, "Add MR");
        assert!(create_calls[0].5);
    }

    #[tokio::test]
    async fn gitlab_existing_mr_wrong_host_disconnected_and_403_behave_safely() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/gl-safe");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        commit_file(&repo.work, "a.txt", "one\n", "gitlab commit");

        let runner = SystemRunner;
        let remote = local_gitlab_remote(&repo.bare);
        let secret = "glpat-never-leak";
        let payload = prepare_payload_with(
            &pool,
            &json!({
                "projectId": proj.id,
                "title": "Add MR",
                "body": "desc",
            }),
            &runner,
            test_find_git,
            &remote,
        )
        .await
        .unwrap();
        let payload_val = serde_json::to_value(&payload).unwrap();
        let cli = FakeCliRunner::new(vec![]);

        // 1. Disconnected / module off stops before pushing or calling GitLab.
        let off = FakeGitlabMrClient::disconnected();
        let err =
            run_open_pull_request_with(&pool, &payload_val, &runner, &cli, &off, fake_bin, &remote)
                .await
                .unwrap_err();
        assert_eq!(err, "Connect GitLab for gitlab.com in Settings first.");
        assert!(off.existing_calls.lock().unwrap().is_empty());
        assert!(!git_sync(&repo.bare, &["show-ref"]).contains("feat/gl-safe"));

        // 2. Wrong connected host stops before pushing or calling GitLab.
        let wrong = FakeGitlabMrClient::connected("git.other.example", secret, Ok(None), None);
        let err = run_open_pull_request_with(
            &pool,
            &payload_val,
            &runner,
            &cli,
            &wrong,
            fake_bin,
            &remote,
        )
        .await
        .unwrap_err();
        assert_eq!(err, "Connect GitLab for gitlab.com in Settings first.");
        assert!(!err.contains(secret));
        assert!(wrong.existing_calls.lock().unwrap().is_empty());
        assert!(!git_sync(&repo.bare, &["show-ref"]).contains("feat/gl-safe"));

        // 3. Existing open MR is returned without pushing.
        let existing = FakeGitlabMrClient::connected(
            "gitlab.com",
            secret,
            Ok(Some(
                "https://gitlab.com/acme/platform/app/-/merge_requests/7".to_string(),
            )),
            None,
        );
        let msg = run_open_pull_request_with(
            &pool,
            &payload_val,
            &runner,
            &cli,
            &existing,
            fake_bin,
            &remote,
        )
        .await
        .unwrap();
        assert_eq!(
            msg,
            "Merge request already open: https://gitlab.com/acme/platform/app/-/merge_requests/7"
        );
        assert!(!msg.contains(secret));
        assert!(!git_sync(&repo.bare, &["show-ref"]).contains("feat/gl-safe"));

        // 4. 403 on create gives the api scope message and never leaks the token.
        let forbidden = FakeGitlabMrClient::connected(
            "gitlab.com",
            secret,
            Ok(None),
            Some(Err(CreateMrError::Forbidden)),
        );
        let err = run_open_pull_request_with(
            &pool,
            &payload_val,
            &runner,
            &cli,
            &forbidden,
            fake_bin,
            &remote,
        )
        .await
        .unwrap_err();
        assert!(err.contains(GITLAB_SCOPE_MSG), "{err}");
        assert!(!err.contains(secret));
        assert_eq!(
            existing_mr_path("acme/platform/app", "feat/gl-safe").unwrap(),
            "projects/acme%2Fplatform%2Fapp/merge_requests?state=opened&source_branch=feat%2Fgl-safe&per_page=1"
        );
    }

    #[tokio::test]
    async fn push_ok_but_pr_create_failed_returns_specific_scrubbed_message() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/half");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        let sha = commit_file(&repo.work, "a.txt", "one\n", "half commit");

        let runner = SystemRunner;
        let remote = local_github_remote(&repo.bare);
        let payload = prepare_payload_with(
            &pool,
            &json!({
                "projectId": proj.id,
                "title": "Halfway",
                "body": "body",
            }),
            &runner,
            test_find_git,
            &remote,
        )
        .await
        .unwrap();
        let payload_val = serde_json::to_value(&payload).unwrap();

        let cli = FakeCliRunner::new(vec![
            ok_out("[]"),
            err_out(
                1,
                "HTTP 403 for https://alice:supersecret@github.com/acme/app.git",
            ),
        ]);
        let gitlab = FakeGitlabMrClient::disconnected();
        let err = run_open_pull_request_with(
            &pool,
            &payload_val,
            &runner,
            &cli,
            &gitlab,
            fake_bin,
            &remote,
        )
        .await
        .unwrap_err();
        assert_eq!(
            err,
            "Pushed feat/half, but opening the pull request failed: HTTP 403 for https://github.com/acme/app.git"
        );
        assert!(!err.contains("supersecret"));

        let bare_sha = git_sync(&repo.bare, &["rev-parse", "refs/heads/feat/half"]);
        assert_eq!(bare_sha, sha);
    }

    #[test]
    fn push_args_never_contain_forbidden_flags() {
        let args = push_args("0123456789abcdef0123456789abcdef01234567", "feat/safe");
        assert_eq!(
            args,
            vec![
                "-c",
                "core.fsmonitor=false",
                "-c",
                "push.followTags=false",
                "push",
                "--recurse-submodules=no",
                "origin",
                "0123456789abcdef0123456789abcdef01234567:refs/heads/feat/safe",
            ]
        );
        for forbidden in [
            "-f",
            "--force",
            "--force-with-lease",
            "--tags",
            "--delete",
            "--no-verify",
            "commit",
            "merge",
        ] {
            assert!(!args.iter().any(|a| a == forbidden));
        }
    }

    #[cfg(windows)]
    #[test]
    fn resolves_gh_from_standard_windows_dirs() {
        use std::ffi::OsString;
        let gh_dirs = sessions::extra_binary_dirs("gh", |k| match k {
            "ProgramFiles" => Some(OsString::from(r"C:\Program Files")),
            _ => None,
        });
        assert!(gh_dirs.contains(&PathBuf::from(r"C:\Program Files\GitHub CLI")));
    }

    #[tokio::test]
    async fn nothing_pushes_before_approval() {
        let (_d, pool) = temp_pool().await;
        let repo = setup_repo("main", "feat/wait");
        let proj = projects::add(&pool, repo.work.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        commit_file(&repo.work, "a.txt", "one\n", "waiting commit");

        let runner = SystemRunner;
        let remote = local_github_remote(&repo.bare);
        let payload = prepare_payload_with(
            &pool,
            &json!({
                "projectId": proj.id,
                "title": "Wait for approval",
                "body": "body",
            }),
            &runner,
            test_find_git,
            &remote,
        )
        .await
        .unwrap();
        let payload_val = serde_json::to_value(&payload).unwrap();
        let now_str = "2026-12-30T10:00:00Z";
        let now = crate::google::calendar::parse_instant(now_str).unwrap();

        let (id, summary) = approvals::propose(&pool, "open_pull_request", &payload_val, now_str)
            .await
            .unwrap();
        assert!(summary.contains("Wait for approval"), "{summary}");
        assert!(summary.contains("project work"), "{summary}");
        assert!(!git_sync(&repo.bare, &["show-ref"]).contains("feat/wait"));

        let row = store::get_approval(&pool, id).await.unwrap().unwrap();
        let cli = FakeCliRunner::new(vec![]);
        let gitlab = FakeGitlabMrClient::disconnected();
        let (runner, remote, cli_ref, gitlab_ref) = (&runner, &remote, &cli, &gitlab);
        let err = approvals::approve_inner(
            &pool,
            id,
            "wrong-digest",
            now,
            |_| true,
            |_, v| {
                let p = pool.clone();
                async move {
                    run_open_pull_request_with(
                        &p, &v, runner, cli_ref, gitlab_ref, fake_bin, remote,
                    )
                    .await
                }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err, approvals::WRONG_DIGEST_MSG);
        assert!(cli.calls.lock().unwrap().is_empty());
        assert!(!git_sync(&repo.bare, &["show-ref"]).contains("feat/wait"));
        assert_eq!(row.status, "pending");
    }
}
