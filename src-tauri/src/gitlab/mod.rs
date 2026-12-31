//! GitLab merge-request code-host provider, talking directly to GitLab REST v4.
//!
//! The personal access token lives in the OS keychain (`gitlab_token`), and
//! every request goes over HTTPS with redirects disabled through `client`; the
//! wire-format parsers below produce the provider-neutral `code_host` shapes.

pub mod client;
pub mod mr_detail;
pub mod mr_diff;
pub mod mrs;
pub mod repositories;

use std::sync::atomic::AtomicU64;

use serde_json::Value;

pub use client::GitlabClient;

/// Default GitLab host when none is saved in settings.
pub const DEFAULT_HOST: &str = "gitlab.com";

/// List pages are capped at 100 by GitLab.
pub const PAGE_LEN: usize = 100;

/// Sanitized failure kinds. Raw GitLab response bodies are never kept or logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GitlabError {
    #[error("GitLab token missing or rejected")]
    NotLoggedIn,
    #[error("network error")]
    Network,
    #[error("rate limited")]
    RateLimited,
    #[error("malformed response")]
    Malformed,
    #[error("server error")]
    Server,
    #[error("api error")]
    Api,
}

/// Percent-encode everything but RFC 3986 unreserved bytes so a project path
/// or branch becomes one safe path/query segment (no raw `/` or `:`).
pub fn percent_encode(raw: &str) -> String {
    raw.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// `projects/<url-encoded path>` for a validated project path.
pub fn project_api_path(repo: &crate::code_host::RepositoryName) -> String {
    format!("projects/{}", percent_encode(&repo.canonical))
}

/// A merge request iid is a positive 32-bit integer.
pub fn valid_iid(iid: i64) -> bool {
    iid > 0 && iid <= i32::MAX as i64
}

/// Everything the GitLab commands need, held as one `AppState` field.
pub struct GitlabState {
    pub client: GitlabClient,
    /// Serializes host/token changes and sync.
    pub lock: tokio::sync::Mutex<()>,
    /// Bumped by every GitLab cache wipe or module disable; guards late writes.
    pub generation: AtomicU64,
}

impl GitlabState {
    pub fn new(client: GitlabClient) -> Self {
        Self {
            client,
            lock: tokio::sync::Mutex::new(()),
            generation: AtomicU64::new(0),
        }
    }
}

/// The elements of a list response (anything else is malformed, never empty).
pub fn page_items(page: &Value) -> Result<&Vec<Value>, GitlabError> {
    page.as_array().ok_or(GitlabError::Malformed)
}

pub(crate) fn str_at(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

/// The user-facing handle of an account object.
pub(crate) fn account_login(account: Option<&Value>) -> Option<String> {
    str_at(account?, "username")
}

/// Avatars are deliberately not surfaced: GitLab serves them from the instance
/// and Gravatar, hosts the webview CSP does not allow. Rows and the drawer fall
/// back to initials. This is the single seam.
pub(crate) fn account_avatar(_account: Option<&Value>) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_host::parse_project_path;
    use serde_json::json;

    #[test]
    fn project_paths_become_one_encoded_segment() {
        let repo = parse_project_path("Acme/platform/api.v2").unwrap();
        assert_eq!(project_api_path(&repo), "projects/Acme%2Fplatform%2Fapi.v2");
        // No raw `:` or `/` can ever come out of the encoder.
        assert_eq!(percent_encode("a:b/c d?"), "a%3Ab%2Fc%20d%3F");
        assert_eq!(percent_encode("é"), "%C3%A9");
    }

    #[test]
    fn iids_are_positive_32_bit() {
        assert!(valid_iid(1) && valid_iid(i32::MAX as i64));
        assert!(!valid_iid(0) && !valid_iid(-3) && !valid_iid(i32::MAX as i64 + 1));
    }

    #[test]
    fn list_pages_must_be_arrays() {
        assert_eq!(page_items(&json!([1, 2])).unwrap().len(), 2);
        assert!(page_items(&json!({ "message": "x" })).is_err());
    }
}
