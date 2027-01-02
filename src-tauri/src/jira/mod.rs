//! Jira Cloud (REST API v3) tracker provider: credential seam, HTTP client,
//! error taxonomy and site-URL validation. Read-only: nothing here writes to Jira.

pub mod adf;
pub mod create;
pub mod issues;

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use serde_json::Value;

use crate::secrets::{SecretError, SecretStore};

/// Neutral ids of every Jira entity (issues, projects, statuses, users) start
/// with this so the frontend can route them to this tracker.
pub const ID_PREFIX: &str = "jr_";

pub fn prefixed(raw: &str) -> String {
    format!("{ID_PREFIX}{raw}")
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum JiraError {
    #[error("network error")]
    Network,
    #[error("authentication failed")]
    Auth,
    #[error("forbidden")]
    Forbidden,
    #[error("bad request")]
    BadRequest,
    #[error("not found")]
    NotFound,
    /// Seconds from `Retry-After`, when the server sent it.
    #[error("rate limited")]
    RateLimited(Option<u64>),
    #[error("server error")]
    Server,
    #[error("api error")]
    Api,
    #[error("malformed response")]
    Malformed,
}

/// Map an HTTP status to an error; `None` for 2xx.
pub fn interpret_status(status: u16, retry_after: Option<u64>) -> Option<JiraError> {
    match status {
        200..=299 => None,
        400 => Some(JiraError::BadRequest),
        401 => Some(JiraError::Auth),
        403 => Some(JiraError::Forbidden),
        404 => Some(JiraError::NotFound),
        429 => Some(JiraError::RateLimited(retry_after)),
        500..=599 => Some(JiraError::Server),
        _ => Some(JiraError::Api),
    }
}

/// Normalize a Jira Cloud site to `https://<name>.atlassian.net`, or `None`
/// when it is anything else. The credential is only ever sent to a host that
/// passes this, so it also bounds where a token can go.
pub fn normalize_site(input: &str) -> Option<String> {
    let lower = input.trim().to_ascii_lowercase();
    let host = match lower.strip_prefix("https://") {
        Some(rest) => rest,
        None if lower.contains("://") => return None,
        None => lower.as_str(),
    };
    let host = host.strip_suffix('/').unwrap_or(host);
    let name = host.strip_suffix(".atlassian.net")?;
    let ok = !name.is_empty()
        && name.len() <= 63
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then(|| format!("https://{host}"))
}

pub fn basic_authorization(email: &str, token: &str) -> String {
    let raw = format!("{email}:{token}");
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw)
    )
}

/// The Basic-auth user part cannot contain `:` or control characters.
pub fn valid_credentials(email: &str, token: &str) -> bool {
    !email.is_empty()
        && !token.is_empty()
        && !email.contains(':')
        && !email.chars().chain(token.chars()).any(char::is_control)
}

pub trait JiraCredentialProvider: Send + Sync {
    /// The API token, or `None` when not configured.
    fn token(&self) -> Result<Option<String>, SecretError>;
}

/// The API token lives in the OS keychain; site and email are plain settings.
pub struct KeychainTokenProvider {
    store: Arc<dyn SecretStore>,
    account: String,
}

impl KeychainTokenProvider {
    pub fn new(store: Arc<dyn SecretStore>, account: impl Into<String>) -> Self {
        Self {
            store,
            account: account.into(),
        }
    }
}

impl JiraCredentialProvider for KeychainTokenProvider {
    fn token(&self) -> Result<Option<String>, SecretError> {
        self.store.get(&self.account)
    }
}

/// Where and how to call Jira. Deliberately no `Debug`: it carries the credential.
#[derive(Clone)]
pub struct JiraConn {
    pub site: String,
    pub authorization: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Method {
    Get,
    Post,
}

#[derive(Debug, Clone)]
pub struct JiraRequest {
    pub method: Method,
    /// An API path such as `/rest/api/3/myself`, or `/rest/agile/1.0/...` for boards.
    pub path: String,
    pub body: Option<Value>,
}

impl JiraRequest {
    pub fn get(path: impl Into<String>) -> Self {
        Self {
            method: Method::Get,
            path: path.into(),
            body: None,
        }
    }

    pub fn post(path: impl Into<String>, body: Value) -> Self {
        Self {
            method: Method::Post,
            path: path.into(),
            body: Some(body),
        }
    }
}

#[derive(Clone)]
pub struct JiraClient {
    http: reqwest::Client,
    timeout: Duration,
}

impl JiraClient {
    pub fn new() -> Result<Self, JiraError> {
        Self::build(REQUEST_TIMEOUT)
    }

    #[cfg(test)]
    pub fn with_timeout(timeout: Duration) -> Result<Self, JiraError> {
        Self::build(timeout)
    }

    fn build(timeout: Duration) -> Result<Self, JiraError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            // Never follow a redirect: the credential must not leave the site.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| JiraError::Network)?;
        Ok(Self { http, timeout })
    }

    pub async fn call(&self, conn: &JiraConn, req: JiraRequest) -> Result<Value, JiraError> {
        let allowed = ["/rest/api/3/", "/rest/agile/1.0/", "/rest/software/1.0/"]
            .iter()
            .any(|prefix| req.path.starts_with(prefix));
        if !allowed || req.path.contains("//") {
            return Err(JiraError::Malformed);
        }
        let url = format!("{}{}", conn.site, req.path);
        let builder = match req.method {
            Method::Get => self.http.get(url),
            Method::Post => self.http.post(url),
        };
        let builder = builder
            .timeout(self.timeout)
            .header("Authorization", &conn.authorization)
            .header("Accept", "application/json");
        let builder = match req.body {
            Some(body) => builder.json(&body),
            None => builder,
        };
        let resp = builder.send().await.map_err(|_| JiraError::Network)?;
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        if let Some(err) = interpret_status(resp.status().as_u16(), retry_after) {
            return Err(err);
        }
        let text = resp.text().await.map_err(|_| JiraError::Network)?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|_| JiraError::Malformed)
    }
}

/// Everything the Jira commands need, held as one `AppState` field.
pub struct JiraState {
    pub credentials: Arc<dyn JiraCredentialProvider>,
    pub client: JiraClient,
    /// Serializes credential mutations and sync.
    pub lock: tokio::sync::Mutex<()>,
    /// Bumped by every Jira cache wipe or module disable; guards late writes.
    pub generation: AtomicU64,
    /// Epoch-seconds deadline before which requests are suppressed after a 429 (0 = none).
    pub rate_limited_until: AtomicU64,
}

impl JiraState {
    pub fn new(credentials: Arc<dyn JiraCredentialProvider>, client: JiraClient) -> Self {
        Self {
            credentials,
            client,
            lock: tokio::sync::Mutex::new(()),
            generation: AtomicU64::new(0),
            rate_limited_until: AtomicU64::new(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_is_normalized_and_restricted_to_atlassian_cloud() {
        for (input, expected) in [
            ("https://acme.atlassian.net", "https://acme.atlassian.net"),
            (
                "  HTTPS://Acme.Atlassian.Net/ ",
                "https://acme.atlassian.net",
            ),
            ("acme.atlassian.net", "https://acme.atlassian.net"),
            (
                "https://my-team-2.atlassian.net/",
                "https://my-team-2.atlassian.net",
            ),
        ] {
            assert_eq!(normalize_site(input).as_deref(), Some(expected), "{input}");
        }
        for bad in [
            "",
            "http://acme.atlassian.net",
            "https://atlassian.net",
            "https://.atlassian.net",
            "https://-a.atlassian.net",
            "https://evil.com/acme.atlassian.net",
            "https://acme.atlassian.net.evil.com",
            "https://acme.atlassian.net/jira",
            "https://user@acme.atlassian.net",
            "https://acme.atlassian.net:8443",
            "https://a.b.atlassian.net",
            "https://ac me.atlassian.net",
            "ftp://acme.atlassian.net",
        ] {
            assert_eq!(normalize_site(bad), None, "{bad}");
        }
    }

    #[test]
    fn statuses_map_to_the_sanitized_taxonomy() {
        assert_eq!(interpret_status(200, None), None);
        assert_eq!(interpret_status(400, None), Some(JiraError::BadRequest));
        assert_eq!(interpret_status(401, None), Some(JiraError::Auth));
        assert_eq!(interpret_status(403, None), Some(JiraError::Forbidden));
        assert_eq!(
            interpret_status(429, Some(30)),
            Some(JiraError::RateLimited(Some(30)))
        );
        assert_eq!(interpret_status(503, None), Some(JiraError::Server));
        assert_eq!(interpret_status(404, None), Some(JiraError::NotFound));
        assert_eq!(interpret_status(418, None), Some(JiraError::Api));
    }

    #[test]
    fn basic_auth_encodes_email_and_token() {
        assert_eq!(basic_authorization("a@b.c", "tok"), "Basic YUBiLmM6dG9r");
        assert!(!valid_credentials("a:b@c.d", "t"));
        assert!(!valid_credentials("a@b.c", ""));
        assert!(valid_credentials("a@b.c", "ATATT3x"));
    }
}
