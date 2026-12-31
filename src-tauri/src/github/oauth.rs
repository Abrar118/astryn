//! GitHub OAuth 2.0 device authorization flow: pure parsing, validation, and a
//! small bounded HTTP client. No client secret is ever used or stored.

use serde_json::Value;
use std::time::Duration;

pub const DEFAULT_BASE_URL: &str = "https://github.com";
pub const VERIFICATION_URI: &str = "https://github.com/login/device";
pub const SCOPE: &str = "repo";
const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
const MAX_BODY_BYTES: usize = 64 * 1024;

/// Sanitized failures from the GitHub device flow. Never carries GitHub's raw
/// response text or any secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OAuthError {
    Network,
    RateLimited,
    Server,
    Malformed,
    DeviceFlowDisabled,
    IncorrectClientCredentials,
    Failed,
}

/// Device-code payload returned by `/login/device/code`. Intentionally does NOT
/// derive `Debug` because it holds the secret `device_code`.
#[derive(Clone, PartialEq)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: i64,
    pub interval: i64,
}

/// Granted OAuth access token. Intentionally does NOT derive `Debug`.
#[derive(Clone, PartialEq)]
pub struct OAuthToken {
    pub access_token: String,
}

/// Outcome of one poll of `/login/oauth/access_token`. Intentionally does NOT
/// derive `Debug` because `Granted` carries the access token.
#[derive(Clone, PartialEq)]
pub enum TokenPoll {
    Granted(OAuthToken),
    Pending,
    /// `slow_down`, optionally carrying the server-suggested interval (seconds).
    SlowDown(Option<i64>),
    Declined,
    Expired,
    DeviceFlowDisabled,
    IncorrectClientCredentials,
    Failed,
}

/// GitHub OAuth App client IDs are 10 to 40 ASCII letters, digits, or `.`.
pub fn valid_client_id(s: &str) -> bool {
    (10..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
}

/// Only the exact GitHub device-verification URL is ever accepted.
pub fn valid_verification_uri(s: &str) -> bool {
    s == VERIFICATION_URI
}

fn non_empty_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn parse_device_code(body: &str) -> Result<DeviceCode, OAuthError> {
    let v: Value = serde_json::from_str(body).map_err(|_| OAuthError::Malformed)?;
    if let Some(err) = v.get("error") {
        return Err(match err.as_str() {
            Some("device_flow_disabled") => OAuthError::DeviceFlowDisabled,
            // GitHub answers an unknown client ID here with 404 `{"error":"Not Found"}`.
            Some("incorrect_client_credentials" | "Not Found") => {
                OAuthError::IncorrectClientCredentials
            }
            _ => OAuthError::Failed,
        });
    }
    let verification_uri = non_empty_str(&v, "verification_uri").ok_or(OAuthError::Malformed)?;
    if !valid_verification_uri(&verification_uri) {
        return Err(OAuthError::Malformed);
    }
    Ok(DeviceCode {
        device_code: non_empty_str(&v, "device_code").ok_or(OAuthError::Malformed)?,
        user_code: non_empty_str(&v, "user_code").ok_or(OAuthError::Malformed)?,
        verification_uri,
        expires_in: v.get("expires_in").and_then(Value::as_i64).unwrap_or(900),
        interval: v
            .get("interval")
            .and_then(Value::as_i64)
            .unwrap_or(5)
            .max(1),
    })
}

pub fn parse_token_response(body: &str) -> Result<TokenPoll, OAuthError> {
    let v: Value = serde_json::from_str(body).map_err(|_| OAuthError::Malformed)?;
    if let Some(err) = v.get("error") {
        return Ok(match err.as_str() {
            Some("authorization_pending") => TokenPoll::Pending,
            Some("slow_down") => {
                TokenPoll::SlowDown(v.get("interval").and_then(Value::as_i64).filter(|&n| n > 0))
            }
            Some("access_denied") => TokenPoll::Declined,
            Some("expired_token") => TokenPoll::Expired,
            Some("device_flow_disabled") => TokenPoll::DeviceFlowDisabled,
            Some("incorrect_client_credentials") => TokenPoll::IncorrectClientCredentials,
            _ => TokenPoll::Failed,
        });
    }
    let access_token = non_empty_str(&v, "access_token").ok_or(OAuthError::Malformed)?;
    let token_type = non_empty_str(&v, "token_type").ok_or(OAuthError::Malformed)?;
    if !token_type.eq_ignore_ascii_case("bearer") {
        return Err(OAuthError::Malformed);
    }
    Ok(TokenPoll::Granted(OAuthToken { access_token }))
}

#[derive(Clone)]
pub struct GitHubOAuthClient {
    http: reqwest::Client,
    base_url: String,
}

impl GitHubOAuthClient {
    pub fn new() -> Result<Self, OAuthError> {
        Self::with_base_url(DEFAULT_BASE_URL)
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Result<Self, OAuthError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| OAuthError::Network)?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
        })
    }

    async fn post_form(&self, path: &str, form: &[(&str, &str)]) -> Result<String, OAuthError> {
        let url = format!("{}{}", self.base_url, path);
        let mut resp = self
            .http
            .post(&url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, "astryn")
            .form(form)
            .send()
            .await
            .map_err(|_| OAuthError::Network)?;
        let status = resp.status();
        if status.is_redirection() {
            return Err(OAuthError::Malformed);
        }
        if status.as_u16() == 429 {
            return Err(OAuthError::RateLimited);
        }
        if status.is_server_error() {
            return Err(OAuthError::Server);
        }
        if resp
            .content_length()
            .is_some_and(|len| len > MAX_BODY_BYTES as u64)
        {
            return Err(OAuthError::Malformed);
        }
        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| OAuthError::Network)? {
            if chunk.len() > MAX_BODY_BYTES - buf.len() {
                return Err(OAuthError::Malformed);
            }
            buf.extend_from_slice(&chunk);
        }
        String::from_utf8(buf).map_err(|_| OAuthError::Malformed)
    }

    pub async fn request_device_code(&self, client_id: &str) -> Result<DeviceCode, OAuthError> {
        let body = self
            .post_form(
                "/login/device/code",
                &[("client_id", client_id), ("scope", SCOPE)],
            )
            .await?;
        parse_device_code(&body)
    }

    pub async fn poll_access_token(
        &self,
        client_id: &str,
        device_code: &str,
    ) -> Result<TokenPoll, OAuthError> {
        let body = self
            .post_form(
                "/login/oauth/access_token",
                &[
                    ("client_id", client_id),
                    ("device_code", device_code),
                    ("grant_type", GRANT_TYPE),
                ],
            )
            .await?;
        parse_token_response(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn validates_client_id() {
        assert!(valid_client_id("Ov23liAbCd"));
        assert!(valid_client_id("1234567890.abcdef1234567890.abcdef1234"));
        assert!(!valid_client_id("short1234"));
        assert!(!valid_client_id(&"a".repeat(41)));
        assert!(!valid_client_id("bad_client_id"));
        assert!(!valid_client_id("bad-client-id"));
        assert!(!valid_client_id("bad client id"));
        assert!(!valid_client_id(""));
    }

    #[test]
    fn validates_verification_uri() {
        assert!(valid_verification_uri("https://github.com/login/device"));
        assert!(!valid_verification_uri("http://github.com/login/device"));
        assert!(!valid_verification_uri("https://github.com/login/device/"));
        assert!(!valid_verification_uri(
            "https://github.com/login/device?x=1"
        ));
        assert!(!valid_verification_uri("https://evil.example/login/device"));
        assert!(!valid_verification_uri(
            "https://github.com.evil.example/login/device"
        ));
    }

    #[test]
    fn parses_device_code_response() {
        let d = parse_device_code(
            r#"{"device_code":"dev-secret","user_code":"WDJB-MJHT",
                "verification_uri":"https://github.com/login/device",
                "expires_in":900,"interval":5}"#,
        )
        .unwrap();
        assert_eq!(d.device_code, "dev-secret");
        assert_eq!(d.user_code, "WDJB-MJHT");
        assert_eq!(d.verification_uri, "https://github.com/login/device");
        assert_eq!((d.expires_in, d.interval), (900, 5));

        let defaults = parse_device_code(
            r#"{"device_code":"dev","user_code":"CODE",
                "verification_uri":"https://github.com/login/device"}"#,
        )
        .unwrap();
        assert_eq!((defaults.expires_in, defaults.interval), (900, 5));
    }

    #[test]
    fn rejects_invalid_or_error_device_code_responses() {
        assert_eq!(
            parse_device_code(r#"{"error":"device_flow_disabled"}"#).err(),
            Some(OAuthError::DeviceFlowDisabled)
        );
        assert_eq!(
            parse_device_code(r#"{"error":"incorrect_client_credentials"}"#).err(),
            Some(OAuthError::IncorrectClientCredentials)
        );
        assert_eq!(
            parse_device_code(r#"{"error":"something_else"}"#).err(),
            Some(OAuthError::Failed)
        );
        assert_eq!(
            parse_device_code(
                r#"{"device_code":"d","user_code":"c","verification_uri":"https://evil.example/login/device"}"#,
            )
            .err(),
            Some(OAuthError::Malformed)
        );
        assert_eq!(
            parse_device_code(
                r#"{"device_code":"","user_code":"c","verification_uri":"https://github.com/login/device"}"#,
            )
            .err(),
            Some(OAuthError::Malformed)
        );
        assert_eq!(parse_device_code("{}").err(), Some(OAuthError::Malformed));
        assert_eq!(
            parse_device_code("not json").err(),
            Some(OAuthError::Malformed)
        );
    }

    #[test]
    fn parses_token_outcomes() {
        let p = |body: &str| parse_token_response(body).unwrap();
        assert!(matches!(
            p(r#"{"error":"authorization_pending"}"#),
            TokenPoll::Pending
        ));
        assert!(matches!(
            p(r#"{"error":"slow_down"}"#),
            TokenPoll::SlowDown(None)
        ));
        assert!(matches!(
            p(r#"{"error":"slow_down","interval":12}"#),
            TokenPoll::SlowDown(Some(12))
        ));
        assert!(matches!(
            p(r#"{"error":"access_denied"}"#),
            TokenPoll::Declined
        ));
        assert!(matches!(
            p(r#"{"error":"expired_token"}"#),
            TokenPoll::Expired
        ));
        assert!(matches!(
            p(r#"{"error":"device_flow_disabled"}"#),
            TokenPoll::DeviceFlowDisabled
        ));
        assert!(matches!(
            p(r#"{"error":"incorrect_client_credentials"}"#),
            TokenPoll::IncorrectClientCredentials
        ));
        assert!(matches!(
            p(r#"{"error":"bad_verification_code"}"#),
            TokenPoll::Failed
        ));
        assert!(matches!(p(r#"{"error":123}"#), TokenPoll::Failed));
    }

    #[test]
    fn parses_bearer_grant_only() {
        for token_type in ["bearer", "Bearer", "BEARER"] {
            let body = format!(r#"{{"access_token":"gho_abc","token_type":"{token_type}"}}"#);
            match parse_token_response(&body).unwrap() {
                TokenPoll::Granted(t) => assert_eq!(t.access_token, "gho_abc"),
                _ => panic!("expected Granted for token_type={token_type}"),
            }
        }
        for bad in [
            r#"{"access_token":"","token_type":"bearer"}"#,
            r#"{"token_type":"bearer"}"#,
            r#"{"access_token":"gho_abc"}"#,
            r#"{"access_token":"gho_abc","token_type":"mac"}"#,
            "not json",
        ] {
            assert_eq!(
                parse_token_response(bad).err(),
                Some(OAuthError::Malformed),
                "{bad}"
            );
        }
    }

    async fn read_http_request(
        socket: &mut tokio::net::TcpStream,
    ) -> (String, Vec<String>, String) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            let n = socket.read(&mut tmp).await.unwrap();
            assert!(n > 0, "unexpected EOF before headers finished");
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let mut lines = head.split("\r\n");
        let request_line = lines.next().unwrap_or_default().to_string();
        let headers: Vec<String> = lines
            .filter(|l| !l.is_empty())
            .map(|l| l.to_ascii_lowercase())
            .collect();
        let content_length = headers
            .iter()
            .find_map(|h| h.strip_prefix("content-length:"))
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        while buf.len() - header_end < content_length {
            let n = socket.read(&mut tmp).await.unwrap();
            assert!(n > 0, "unexpected EOF before body finished");
            buf.extend_from_slice(&tmp[..n]);
        }
        let body =
            String::from_utf8_lossy(&buf[header_end..header_end + content_length]).into_owned();
        (request_line, headers, body)
    }

    async fn spawn_once(
        status: &str,
        extra_headers: &str,
        body: String,
    ) -> (
        String,
        tokio::task::JoinHandle<(String, Vec<String>, String)>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_string();
        let extra_headers = extra_headers.to_string();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let req = read_http_request(&mut socket).await;
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.shutdown().await;
            req
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn client_posts_exact_forms_headers_and_refuses_redirects() {
        let device_body = r#"{"device_code":"dev-123","user_code":"ABCD-EFGH","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#;
        let (base, handle) = spawn_once("200 OK", "", device_body.into()).await;
        let client = GitHubOAuthClient::with_base_url(&base).unwrap();
        let code = client
            .request_device_code("Ov23liTestClient1")
            .await
            .unwrap();
        let (line, headers, body) = handle.await.unwrap();
        assert_eq!(line, "POST /login/device/code HTTP/1.1");
        assert!(headers.iter().any(|h| h == "accept: application/json"));
        assert!(headers.iter().any(|h| h == "user-agent: astryn"));
        assert_eq!(body, "client_id=Ov23liTestClient1&scope=repo");
        assert_eq!(code.user_code, "ABCD-EFGH");

        let token_body = r#"{"access_token":"gho_live","token_type":"bearer","scope":"repo"}"#;
        let (base, handle) = spawn_once("200 OK", "", token_body.into()).await;
        let client = GitHubOAuthClient::with_base_url(&base).unwrap();
        let poll = client
            .poll_access_token("Ov23liTestClient1", "dev-123")
            .await
            .unwrap();
        let (line, headers, body) = handle.await.unwrap();
        assert_eq!(line, "POST /login/oauth/access_token HTTP/1.1");
        assert!(headers.iter().any(|h| h == "accept: application/json"));
        assert!(headers.iter().any(|h| h == "user-agent: astryn"));
        assert_eq!(
            body,
            "client_id=Ov23liTestClient1&device_code=dev-123&grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"
        );
        match poll {
            TokenPoll::Granted(t) => assert_eq!(t.access_token, "gho_live"),
            _ => panic!("expected Granted"),
        }

        // Redirect must not be followed.
        let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target.local_addr().unwrap();
        let (base, handle) = spawn_once(
            "302 Found",
            &format!("Location: http://{target_addr}/stolen\r\n"),
            String::new(),
        )
        .await;
        let client = GitHubOAuthClient::with_base_url(&base).unwrap();
        let res = client.request_device_code("Ov23liTestClient1").await;
        assert_eq!(res.err(), Some(OAuthError::Malformed));
        let _ = handle.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), target.accept())
                .await
                .is_err(),
            "redirect target must not be contacted"
        );

        // Status mapping and 64 KB body cap.
        let (base, handle) = spawn_once("429 Too Many Requests", "", "{}".into()).await;
        let client = GitHubOAuthClient::with_base_url(&base).unwrap();
        assert_eq!(
            client.request_device_code("Ov23liTestClient1").await.err(),
            Some(OAuthError::RateLimited)
        );
        let _ = handle.await.unwrap();

        let (base, handle) = spawn_once("502 Bad Gateway", "", "{}".into()).await;
        let client = GitHubOAuthClient::with_base_url(&base).unwrap();
        assert_eq!(
            client.request_device_code("Ov23liTestClient1").await.err(),
            Some(OAuthError::Server)
        );
        let _ = handle.await.unwrap();

        let big = "x".repeat(MAX_BODY_BYTES + 1);
        let (base, handle) = spawn_once("200 OK", "", big).await;
        let client = GitHubOAuthClient::with_base_url(&base).unwrap();
        assert_eq!(
            client.request_device_code("Ov23liTestClient1").await.err(),
            Some(OAuthError::Malformed)
        );
        let _ = handle.await;
    }

    #[test]
    fn an_unknown_client_id_is_named_as_such() {
        assert!(matches!(
            parse_device_code(r#"{"error":"Not Found"}"#),
            Err(OAuthError::IncorrectClientCredentials)
        ));
    }
}
