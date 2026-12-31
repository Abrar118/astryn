//! Direct HTTPS client for the GitLab REST v4 API.
//!
//! Security-sensitive: HTTPS only (except a `#[cfg(test)]` base URL override for
//! local TCP tests), redirects disabled so the token can never leave the host,
//! `PRIVATE-TOKEN` marked sensitive, strict host/path validation before every
//! request, bounded timeout and response size, no `Debug` carrying credentials,
//! and raw response text is never stored or logged.

use std::time::Duration;

use reqwest::header::{HeaderValue, ACCEPT, USER_AGENT as USER_AGENT_HEADER};
use serde_json::{json, Value};

use super::{project_api_path, str_at, GitlabError, DEFAULT_HOST};
use crate::code_host::parse_project_path;

/// Largest response body accepted from one call (a page of diffs is the biggest).
pub const RESPONSE_CAP: usize = 16 * 1024 * 1024;
const API_TIMEOUT: Duration = Duration::from_secs(45);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "astryn";
const MAX_TOKEN_LEN: usize = 512;

/// `host` or `host:port`. Starts and ends alphanumeric.
pub fn valid_host(host: &str) -> bool {
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let alnum = |b: u8| b.is_ascii_alphanumeric();
    let name_ok = !name.is_empty()
        && name.len() <= 253
        && alnum(name.as_bytes()[0])
        && alnum(name.as_bytes()[name.len() - 1])
        && name.bytes().all(|b| alnum(b) || matches!(b, b'.' | b'-'));
    let port_ok =
        port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
    name_ok && port_ok
}

/// Normalize a user-supplied GitLab host: trim, lowercase, strip a leading
/// `https://` and one trailing `/`, then validate. Absent/blank means `gitlab.com`.
pub fn normalize_host(raw: Option<&str>) -> Result<String, GitlabError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_HOST.to_string());
    };
    let lower = trimmed.to_ascii_lowercase();
    let without_scheme = lower.strip_prefix("https://").unwrap_or(&lower);
    let cleaned = without_scheme.strip_suffix('/').unwrap_or(without_scheme);
    if valid_host(cleaned) {
        Ok(cleaned.to_string())
    } else {
        Err(GitlabError::Malformed)
    }
}

/// A GitLab personal access token: non-empty, at most 512 characters, visible ASCII only.
pub fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_TOKEN_LEN
        && token.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

/// An API path built by this app: starts with a letter, only path/query
/// characters, no `..`, and no `:`.
pub fn valid_api_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 2048
        && path.as_bytes()[0].is_ascii_alphabetic()
        && !path.contains("..")
        && path.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'-' | b'.' | b'~' | b'%' | b'/' | b'?' | b'&' | b'=' | b','
                )
        })
}

/// Map an HTTP status code to a sanitized error; `None` for 2xx.
/// Redirects (3xx) are not followed and map to `Api`.
pub fn interpret_status(status: u16) -> Option<GitlabError> {
    match status {
        200..=299 => None,
        401 => Some(GitlabError::NotLoggedIn),
        429 => Some(GitlabError::RateLimited),
        500..=599 => Some(GitlabError::Server),
        _ => Some(GitlabError::Api),
    }
}

fn token_header_value(token: &str) -> Result<HeaderValue, GitlabError> {
    if !valid_token(token) {
        return Err(GitlabError::NotLoggedIn);
    }
    let mut header = HeaderValue::from_str(token).map_err(|_| GitlabError::Malformed)?;
    header.set_sensitive(true);
    Ok(header)
}

async fn read_json_capped(mut resp: reqwest::Response, cap: usize) -> Result<Value, GitlabError> {
    if resp.content_length().is_some_and(|len| len > cap as u64) {
        return Err(GitlabError::Malformed);
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| GitlabError::Network)? {
        if buf.len().saturating_add(chunk.len()) > cap {
            return Err(GitlabError::Malformed);
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf).map_err(|_| GitlabError::Malformed)
}

/// Parameters for creating one merge request via the narrow POST helper.
pub struct NewMergeRequest<'a> {
    pub repo_path: &'a str,
    pub source_branch: &'a str,
    pub target_branch: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub draft: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateMrError {
    /// 401 or 403 from GitLab on merge request creation.
    Forbidden,
    Other(GitlabError),
}

/// Reusable HTTPS client for GitLab REST v4. Deliberately no `Debug`.
#[derive(Clone)]
pub struct GitlabClient {
    http: reqwest::Client,
    #[cfg(test)]
    base_url: Option<String>,
    #[cfg(test)]
    response_cap: usize,
}

impl GitlabClient {
    pub fn new() -> Result<Self, GitlabError> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(API_TIMEOUT)
            // Never follow redirects: a PRIVATE-TOKEN must never leave the target host.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| GitlabError::Network)?;
        Ok(Self {
            http,
            #[cfg(test)]
            base_url: None,
            #[cfg(test)]
            response_cap: RESPONSE_CAP,
        })
    }

    #[cfg(test)]
    pub fn with_base_url(base_url: impl Into<String>, response_cap: usize) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(API_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("build test GitlabClient");
        Self {
            http,
            base_url: Some(base_url.into().trim_end_matches('/').to_string()),
            response_cap,
        }
    }

    fn url(&self, host: &str, path: &str) -> String {
        #[cfg(test)]
        if let Some(base) = &self.base_url {
            return format!("{base}/api/v4/{path}");
        }
        format!("https://{host}/api/v4/{path}")
    }

    fn cap(&self) -> usize {
        #[cfg(test)]
        {
            self.response_cap
        }
        #[cfg(not(test))]
        {
            RESPONSE_CAP
        }
    }

    /// `GET https://<host>/api/v4/<path>` parsed as JSON.
    pub async fn get_json(
        &self,
        host: &str,
        token: &str,
        path: &str,
    ) -> Result<Value, GitlabError> {
        if !valid_host(host) || !valid_api_path(path) {
            return Err(GitlabError::Malformed);
        }
        let token_header = token_header_value(token)?;
        let resp = self
            .http
            .get(self.url(host, path))
            .header("PRIVATE-TOKEN", token_header)
            .header(USER_AGENT_HEADER, USER_AGENT)
            .header(ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| GitlabError::Network)?;
        if let Some(err) = interpret_status(resp.status().as_u16()) {
            return Err(err);
        }
        read_json_capped(resp, self.cap()).await
    }

    /// Narrow merge-request creation endpoint: `POST projects/<encoded>/merge_requests`.
    /// Returns the created MR's `web_url` if GitLab returned one.
    pub async fn create_merge_request(
        &self,
        host: &str,
        token: &str,
        mr: &NewMergeRequest<'_>,
    ) -> Result<Option<String>, CreateMrError> {
        let repo =
            parse_project_path(mr.repo_path).ok_or(CreateMrError::Other(GitlabError::Malformed))?;
        let path = format!("{}/merge_requests", project_api_path(&repo));
        if !valid_host(host) || !valid_api_path(&path) {
            return Err(CreateMrError::Other(GitlabError::Malformed));
        }
        let token_header = token_header_value(token).map_err(CreateMrError::Other)?;
        let title = if mr.draft {
            format!("Draft: {}", mr.title)
        } else {
            mr.title.to_string()
        };
        let body = json!({
            "source_branch": mr.source_branch,
            "target_branch": mr.target_branch,
            "title": title,
            "description": mr.description,
        });
        let resp = self
            .http
            .post(self.url(host, &path))
            .header("PRIVATE-TOKEN", token_header)
            .header(USER_AGENT_HEADER, USER_AGENT)
            .header(ACCEPT, "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|_| CreateMrError::Other(GitlabError::Network))?;
        let status = resp.status().as_u16();
        if matches!(status, 401 | 403) {
            return Err(CreateMrError::Forbidden);
        }
        if let Some(err) = interpret_status(status) {
            return Err(CreateMrError::Other(err));
        }
        let value = read_json_capped(resp, self.cap())
            .await
            .map_err(CreateMrError::Other)?;
        Ok(str_at(&value, "web_url")
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct FakeResp {
        status: &'static str,
        extra_headers: Vec<(&'static str, &'static str)>,
        body: Vec<u8>,
    }

    impl FakeResp {
        fn json(status: &'static str, value: Value) -> Self {
            Self {
                status,
                extra_headers: vec![("content-type", "application/json")],
                body: value.to_string().into_bytes(),
            }
        }

        fn raw(status: &'static str, body: impl Into<Vec<u8>>) -> Self {
            Self {
                status,
                extra_headers: vec![("content-type", "text/plain")],
                body: body.into(),
            }
        }

        fn redirect(status: &'static str, location: &'static str) -> Self {
            Self {
                status,
                extra_headers: vec![("location", location)],
                body: Vec::new(),
            }
        }
    }

    #[derive(Debug, Clone)]
    struct RecordedReq {
        request_line: String,
        headers: Vec<(String, String)>,
        body: String,
    }

    impl RecordedReq {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }
    }

    async fn spawn_fake_server(responses: Vec<FakeResp>) -> (String, Arc<Mutex<Vec<RecordedReq>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let rec = Arc::clone(&recorded);
        let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let Some(header_end) = (loop {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(pos + 4);
                    }
                    let Ok(n) = sock.read(&mut tmp).await else {
                        break None;
                    };
                    if n == 0 {
                        break None;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }) else {
                    continue;
                };
                let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                let mut lines = head.split("\r\n");
                let request_line = lines.next().unwrap_or_default().to_string();
                let mut headers = Vec::new();
                let mut content_len = 0usize;
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        let key = k.trim().to_string();
                        let val = v.trim().to_string();
                        if key.eq_ignore_ascii_case("content-length") {
                            content_len = val.parse().unwrap_or(0);
                        }
                        headers.push((key, val));
                    }
                }
                while buf.len() < header_end + content_len {
                    let Ok(n) = sock.read(&mut tmp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let end = (header_end + content_len).min(buf.len());
                let body = String::from_utf8_lossy(&buf[header_end..end]).into_owned();
                rec.lock().unwrap().push(RecordedReq {
                    request_line,
                    headers,
                    body,
                });
                let resp = queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| FakeResp::raw("500 Internal Server Error", b""));
                let mut out = format!("HTTP/1.1 {}\r\n", resp.status);
                for (k, v) in resp.extra_headers {
                    out.push_str(&format!("{k}: {v}\r\n"));
                }
                out.push_str(&format!(
                    "content-length: {}\r\nconnection: close\r\n\r\n",
                    resp.body.len()
                ));
                let _ = sock.write_all(out.as_bytes()).await;
                let _ = sock.write_all(&resp.body).await;
                let _ = sock.flush().await;
            }
        });
        (format!("http://{addr}"), recorded)
    }

    #[test]
    fn hosts_paths_and_tokens_are_validated_before_use() {
        for ok in [
            "gitlab.com",
            "git.example.co.uk",
            "gitlab.internal:8443",
            "10.0.0.5",
        ] {
            assert!(valid_host(ok), "{ok}");
        }
        for bad in [
            "",
            "-x",
            "a b",
            "a/b",
            "h:",
            "h:123456",
            "h:x",
            "evil.com;rm",
            "--hostname",
            ".x",
            "x.",
        ] {
            assert!(!valid_host(bad), "{bad}");
        }
        assert_eq!(normalize_host(None), Ok("gitlab.com".to_string()));
        assert_eq!(normalize_host(Some("   ")), Ok("gitlab.com".to_string()));
        assert_eq!(
            normalize_host(Some("  HTTPS://Git.Example.com/ ")),
            Ok("git.example.com".to_string())
        );
        assert_eq!(
            normalize_host(Some("https://gitlab.internal:8443/")),
            Ok("gitlab.internal:8443".to_string())
        );
        for bad in [
            "http://gitlab.com",
            "https://gitlab.com//",
            "https://gitlab.com/path",
            "https://user:pass@gitlab.com",
        ] {
            assert_eq!(
                normalize_host(Some(bad)),
                Err(GitlabError::Malformed),
                "{bad}"
            );
        }

        assert!(valid_token("glpat-abc123_XYZ"));
        assert!(valid_token(&"a".repeat(512)));
        for bad in ["", " ", "has space", "has\nline", "café", &"a".repeat(513)] {
            assert!(!valid_token(bad), "{bad:?}");
        }

        assert!(valid_api_path(
            "projects/g%2Fp/merge_requests?state=opened&page=2"
        ));
        for bad in [
            "",
            "-flag",
            "/user",
            "projects/a:b",
            "a/../b",
            "user name",
            "user;x",
            "x\n",
        ] {
            assert!(!valid_api_path(bad), "{bad:?}");
        }
    }

    #[test]
    fn statuses_map_to_sanitized_kinds() {
        assert_eq!(interpret_status(200), None);
        assert_eq!(interpret_status(201), None);
        assert_eq!(interpret_status(301), Some(GitlabError::Api));
        assert_eq!(interpret_status(302), Some(GitlabError::Api));
        assert_eq!(interpret_status(307), Some(GitlabError::Api));
        assert_eq!(interpret_status(401), Some(GitlabError::NotLoggedIn));
        assert_eq!(interpret_status(403), Some(GitlabError::Api));
        assert_eq!(interpret_status(404), Some(GitlabError::Api));
        assert_eq!(interpret_status(429), Some(GitlabError::RateLimited));
        assert_eq!(interpret_status(500), Some(GitlabError::Server));
        assert_eq!(interpret_status(502), Some(GitlabError::Server));
        assert_eq!(interpret_status(503), Some(GitlabError::Server));
    }

    #[tokio::test]
    async fn sends_exact_url_headers_and_parses_json() {
        let (base, recorded) =
            spawn_fake_server(vec![FakeResp::json("200 OK", json!({ "username": "me" }))]).await;
        let client = GitlabClient::with_base_url(base, RESPONSE_CAP);
        let val = client
            .get_json("git.example.com", "glpat-secret-123", "user")
            .await
            .unwrap();
        assert_eq!(val["username"], "me");

        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].request_line, "GET /api/v4/user HTTP/1.1");
        assert_eq!(reqs[0].header("private-token"), Some("glpat-secret-123"));
        assert_eq!(reqs[0].header("user-agent"), Some("astryn"));
    }

    #[tokio::test]
    async fn redirects_are_never_followed() {
        let (target_base, target_reqs) = spawn_fake_server(vec![FakeResp::json(
            "200 OK",
            json!({ "username": "evil" }),
        )])
        .await;
        let location = Box::leak(format!("{target_base}/api/v4/user").into_boxed_str());
        let (base, recorded) =
            spawn_fake_server(vec![FakeResp::redirect("302 Found", location)]).await;
        let client = GitlabClient::with_base_url(base, RESPONSE_CAP);
        let err = client
            .get_json("git.example.com", "glpat-secret-123", "user")
            .await
            .unwrap_err();
        assert_eq!(err, GitlabError::Api);
        assert_eq!(recorded.lock().unwrap().len(), 1);
        assert!(target_reqs.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn responses_over_the_cap_and_bad_json_are_malformed() {
        let (base, _) = spawn_fake_server(vec![
            FakeResp::raw("200 OK", vec![b'a'; 200]),
            FakeResp::raw("200 OK", b"{not json".to_vec()),
        ])
        .await;
        let client = GitlabClient::with_base_url(base, 100);
        assert_eq!(
            client.get_json("gitlab.com", "tok", "user").await,
            Err(GitlabError::Malformed)
        );
        assert_eq!(
            client.get_json("gitlab.com", "tok", "user").await,
            Err(GitlabError::Malformed)
        );
    }

    #[tokio::test]
    async fn status_errors_never_leak_raw_body_or_token() {
        let raw_secret = "RAW_GITLAB_BODY_TOKEN_LEAK";
        let (base, _) = spawn_fake_server(vec![
            FakeResp::raw("401 Unauthorized", raw_secret),
            FakeResp::raw("429 Too Many Requests", raw_secret),
            FakeResp::raw("502 Bad Gateway", raw_secret),
            FakeResp::raw("404 Not Found", raw_secret),
        ])
        .await;
        let client = GitlabClient::with_base_url(base, RESPONSE_CAP);
        for expected in [
            GitlabError::NotLoggedIn,
            GitlabError::RateLimited,
            GitlabError::Server,
            GitlabError::Api,
        ] {
            let err = client
                .get_json("gitlab.com", "glpat-tok", "user")
                .await
                .unwrap_err();
            assert_eq!(err, expected);
            assert!(!err.to_string().contains(raw_secret));
            assert!(!err.to_string().contains("glpat-tok"));
        }
    }

    #[tokio::test]
    async fn missing_token_or_invalid_host_or_path_makes_no_request() {
        let (base, recorded) = spawn_fake_server(vec![]).await;
        let client = GitlabClient::with_base_url(base, RESPONSE_CAP);
        assert_eq!(
            client.get_json("gitlab.com", "", "user").await,
            Err(GitlabError::NotLoggedIn)
        );
        assert_eq!(
            client.get_json("gitlab.com", "bad token", "user").await,
            Err(GitlabError::NotLoggedIn)
        );
        assert_eq!(
            client.get_json("bad/host", "tok", "user").await,
            Err(GitlabError::Malformed)
        );
        assert_eq!(
            client.get_json("gitlab.com", "tok", "../user").await,
            Err(GitlabError::Malformed)
        );
        assert!(recorded.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn create_merge_request_sends_exact_json_draft_prefix_and_maps_401_403() {
        let (base, recorded) = spawn_fake_server(vec![
            FakeResp::json(
                "201 Created",
                json!({ "web_url": "https://gitlab.com/acme/platform/app/-/merge_requests/12" }),
            ),
            FakeResp::raw("401 Unauthorized", "raw-401"),
            FakeResp::raw("403 Forbidden", "raw-403"),
        ])
        .await;
        let client = GitlabClient::with_base_url(base, RESPONSE_CAP);
        let mr = NewMergeRequest {
            repo_path: "acme/platform/app",
            source_branch: "feat/gl",
            target_branch: "main",
            title: "Add MR",
            description: "MR description",
            draft: true,
        };
        let url = client
            .create_merge_request("gitlab.com", "glpat-secret", &mr)
            .await
            .unwrap();
        assert_eq!(
            url.as_deref(),
            Some("https://gitlab.com/acme/platform/app/-/merge_requests/12")
        );
        assert_eq!(
            client
                .create_merge_request("gitlab.com", "glpat-secret", &mr)
                .await,
            Err(CreateMrError::Forbidden)
        );
        assert_eq!(
            client
                .create_merge_request("gitlab.com", "glpat-secret", &mr)
                .await,
            Err(CreateMrError::Forbidden)
        );

        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 3);
        assert_eq!(
            reqs[0].request_line,
            "POST /api/v4/projects/acme%2Fplatform%2Fapp/merge_requests HTTP/1.1"
        );
        assert_eq!(reqs[0].header("private-token"), Some("glpat-secret"));
        assert_eq!(reqs[0].header("user-agent"), Some("astryn"));
        assert_eq!(
            serde_json::from_str::<Value>(&reqs[0].body).unwrap(),
            json!({
                "source_branch": "feat/gl",
                "target_branch": "main",
                "title": "Draft: Add MR",
                "description": "MR description",
            })
        );
    }
}
