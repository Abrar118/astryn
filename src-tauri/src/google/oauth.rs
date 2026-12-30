//! Google OAuth 2.0 for an installed (desktop) app: PKCE (S256), `state`, the
//! one-shot loopback callback server, and token-endpoint response parsing.
//! Everything except `wait_for_code` is pure; the token HTTP calls live in
//! `GoogleApi` (client.rs).

use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

use super::GoogleError;

pub const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";

/// The one path the loopback server accepts a callback on.
pub const CALLBACK_PATH: &str = "/callback";
/// How long the browser has to finish consent.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

fn random_urlsafe(bytes: usize) -> Result<String, GoogleError> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|_| GoogleError::SignInFailed)?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

/// RFC 7636 code verifier: 32 random bytes -> 43 unreserved characters.
pub fn new_verifier() -> Result<String, GoogleError> {
    random_urlsafe(32)
}

/// S256 challenge: BASE64URL(SHA256(verifier)).
pub fn challenge_s256(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The anti-CSRF `state`: 24 random bytes.
pub fn new_state() -> Result<String, GoogleError> {
    random_urlsafe(24)
}

pub struct AuthParams<'a> {
    pub client_id: &'a str,
    pub redirect_uri: &'a str,
    pub challenge: &'a str,
    pub state: &'a str,
    pub scopes: &'a [String],
    /// `Some("consent")` forces the consent screen (needed for a refresh token
    /// and whenever scopes were added); `Some("select_account consent")` also
    /// opens the account picker when adding another account.
    pub prompt: Option<&'a str>,
    /// Pre-select an account when reconnecting it.
    pub login_hint: Option<&'a str>,
}

pub fn auth_url(p: &AuthParams) -> String {
    let scope = p.scopes.join(" ");
    let mut params = vec![
        ("client_id", p.client_id),
        ("redirect_uri", p.redirect_uri),
        ("response_type", "code"),
        ("scope", scope.as_str()),
        ("state", p.state),
        ("code_challenge", p.challenge),
        ("code_challenge_method", "S256"),
        ("access_type", "offline"),
        ("include_granted_scopes", "true"),
    ];
    if let Some(prompt) = p.prompt {
        params.push(("prompt", prompt));
    }
    if let Some(hint) = p.login_hint.filter(|h| !h.is_empty()) {
        params.push(("login_hint", hint));
    }
    reqwest::Url::parse_with_params(AUTH_URL, params)
        .expect("valid auth url")
        .to_string()
}

/// A client ID from the Cloud console looks like `123-abc.apps.googleusercontent.com`.
pub fn valid_client_id(s: &str) -> bool {
    const SUFFIX: &str = ".apps.googleusercontent.com";
    s.len() > SUFFIX.len()
        && s.len() <= 200
        && s.ends_with(SUFFIX)
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
}

/// What one HTTP request to the loopback server means.
#[derive(Debug, PartialEq, Eq)]
pub enum Callback {
    Code(String),
    /// The user declined (valid state, `error=...`).
    Denied,
    /// Wrong path, wrong state, or no code: ignored, the server keeps waiting.
    Invalid,
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Interpret a request line such as `GET /callback?code=..&state=.. HTTP/1.1`.
pub fn parse_callback(request_line: &str, expected_state: &str) -> Callback {
    let mut parts = request_line.split_whitespace();
    let (Some("GET"), Some(target)) = (parts.next(), parts.next()) else {
        return Callback::Invalid;
    };
    let Ok(url) = reqwest::Url::parse(&format!("http://127.0.0.1{target}")) else {
        return Callback::Invalid;
    };
    if url.path() != CALLBACK_PATH {
        return Callback::Invalid;
    }
    let mut state = None;
    let mut code = None;
    let mut error = false;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "state" => state = Some(v.into_owned()),
            "code" => code = Some(v.into_owned()),
            "error" => error = true,
            _ => {}
        }
    }
    if !state.is_some_and(|s| ct_eq(&s, expected_state)) {
        return Callback::Invalid;
    }
    if error {
        return Callback::Denied;
    }
    match code.filter(|c| !c.is_empty()) {
        Some(c) => Callback::Code(c),
        None => Callback::Invalid,
    }
}

const DONE_PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><title>Astryn</title>\
<body style=\"font:16px system-ui;margin:3rem\"><p>You're signed in. You can close this tab and return to Astryn.</p>";
const FAILED_PAGE: &str = "<!doctype html><meta charset=\"utf-8\"><title>Astryn</title>\
<body style=\"font:16px system-ui;margin:3rem\"><p>Sign-in was not completed. You can close this tab and try again in Astryn.</p>";

async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let msg = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(msg.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Read one request's first line (bounded in size and time).
async fn read_request_line(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let read = async {
        let mut chunk = [0u8; 1024];
        while buf.len() < 8192 && !buf.contains(&b'\n') {
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&buf);
    text.lines().next().map(str::to_string)
}

/// Accept connections until exactly one valid callback arrives, then return
/// its authorization code. Probes (wrong path/state) get a 404 and do not end
/// the wait. Ends early on `cancel` or after `timeout`.
pub async fn wait_for_code(
    listener: TcpListener,
    state: &str,
    timeout: Duration,
    cancel: Arc<Notify>,
) -> Result<String, GoogleError> {
    let serve = async {
        loop {
            let (mut stream, _) = listener
                .accept()
                .await
                .map_err(|_| GoogleError::SignInFailed)?;
            let Some(line) = read_request_line(&mut stream).await else {
                continue;
            };
            match parse_callback(&line, state) {
                Callback::Code(code) => {
                    respond(&mut stream, "200 OK", DONE_PAGE).await;
                    return Ok(code);
                }
                Callback::Denied => {
                    respond(&mut stream, "200 OK", FAILED_PAGE).await;
                    return Err(GoogleError::SignInFailed);
                }
                Callback::Invalid => respond(&mut stream, "404 Not Found", "").await,
            }
        }
    };
    tokio::select! {
        r = serve => r,
        _ = cancel.notified() => Err(GoogleError::SignInFailed),
        _ = tokio::time::sleep(timeout) => Err(GoogleError::SignInFailed),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TokenGrant {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: u64,
    /// Every scope the grant now covers (includes earlier grants when
    /// `include_granted_scopes=true`).
    pub scopes: Vec<String>,
    /// Account email from the OpenID `id_token`, when present.
    pub email: Option<String>,
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(str::to_string)
}

/// The `email` claim of an `id_token` received directly from the token
/// endpoint over TLS (so the signature need not be checked to display it).
pub fn email_from_id_token(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    str_field(&claims, "email").filter(|e| !e.is_empty())
}

/// Interpret a token-endpoint body (code exchange or refresh). Error bodies
/// arrive with HTTP 400/401, so the status is not consulted.
pub fn parse_token_response(body: &str) -> Result<TokenGrant, GoogleError> {
    let v: Value = serde_json::from_str(body).map_err(|_| GoogleError::Malformed)?;
    if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
        return Err(match err {
            "invalid_grant" => GoogleError::Auth,
            "invalid_client" | "unauthorized_client" | "redirect_uri_mismatch" => {
                GoogleError::InvalidClient
            }
            _ => GoogleError::Api(400),
        });
    }
    Ok(TokenGrant {
        access_token: str_field(&v, "access_token").ok_or(GoogleError::Malformed)?,
        refresh_token: str_field(&v, "refresh_token").filter(|t| !t.is_empty()),
        expires_in: v.get("expires_in").and_then(|n| n.as_u64()).unwrap_or(3600),
        scopes: str_field(&v, "scope")
            .map(|s| s.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default(),
        email: str_field(&v, "id_token").and_then(|t| email_from_id_token(&t)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_the_rfc_7636_vector() {
        // RFC 7636 appendix B.
        assert_eq!(
            challenge_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn verifier_and_state_are_url_safe_and_unique() {
        let (v1, v2) = (new_verifier().unwrap(), new_verifier().unwrap());
        assert_eq!(v1.len(), 43);
        assert_ne!(v1, v2);
        assert!(v1
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_ne!(new_state().unwrap(), new_state().unwrap());
    }

    #[test]
    fn auth_url_carries_the_required_parameters() {
        let scopes = vec!["openid".to_string(), "email".to_string()];
        let url = reqwest::Url::parse(&auth_url(&AuthParams {
            client_id: "id.apps.googleusercontent.com",
            redirect_uri: "http://127.0.0.1:5555/callback",
            challenge: "chal",
            state: "st",
            scopes: &scopes,
            prompt: Some("consent"),
            login_hint: Some("me@corp.example"),
        }))
        .unwrap();
        assert_eq!(url.host_str(), Some("accounts.google.com"));
        let q: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["access_type"], "offline");
        assert_eq!(q["include_granted_scopes"], "true");
        assert_eq!(q["prompt"], "consent");
        assert_eq!(q["login_hint"], "me@corp.example");
        assert_eq!(q["scope"], "openid email");
        assert_eq!(q["redirect_uri"], "http://127.0.0.1:5555/callback");
        assert_eq!(q["state"], "st");
    }

    #[test]
    fn callback_requires_path_and_state() {
        let ok = parse_callback("GET /callback?state=abc&code=4%2Fxyz HTTP/1.1", "abc");
        assert_eq!(ok, Callback::Code("4/xyz".into()));
        for bad in [
            "GET /callback?state=zzz&code=c HTTP/1.1",
            "GET /callback?code=c HTTP/1.1",
            "GET /other?state=abc&code=c HTTP/1.1",
            "GET /callback?state=abc HTTP/1.1",
            "POST /callback?state=abc&code=c HTTP/1.1",
            "garbage",
        ] {
            assert_eq!(parse_callback(bad, "abc"), Callback::Invalid, "{bad}");
        }
        assert_eq!(
            parse_callback(
                "GET /callback?state=abc&error=access_denied HTTP/1.1",
                "abc"
            ),
            Callback::Denied
        );
        // A forged denial with the wrong state is not trusted either.
        assert_eq!(
            parse_callback("GET /callback?state=no&error=access_denied HTTP/1.1", "abc"),
            Callback::Invalid
        );
    }

    async fn get(port: u16, target: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn loopback_ignores_probes_and_accepts_one_valid_callback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(wait_for_code(
            listener,
            "good-state",
            Duration::from_secs(10),
            Arc::new(Notify::new()),
        ));
        assert!(get(port, "/favicon.ico").await.starts_with("HTTP/1.1 404"));
        assert!(get(port, "/callback?state=bad&code=evil")
            .await
            .starts_with("HTTP/1.1 404"));
        let page = get(port, "/callback?state=good-state&code=the-code").await;
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("close this tab"));
        assert_eq!(server.await.unwrap().unwrap(), "the-code");
    }

    #[tokio::test]
    async fn loopback_ends_on_cancel_and_on_timeout() {
        let cancel = Arc::new(Notify::new());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let waiting = tokio::spawn(wait_for_code(
            listener,
            "s",
            Duration::from_secs(10),
            cancel.clone(),
        ));
        cancel.notify_one();
        assert_eq!(
            waiting.await.unwrap().unwrap_err(),
            GoogleError::SignInFailed
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let timed_out = wait_for_code(
            listener,
            "s",
            Duration::from_millis(50),
            Arc::new(Notify::new()),
        )
        .await;
        assert_eq!(timed_out.unwrap_err(), GoogleError::SignInFailed);
    }

    #[test]
    fn parses_a_token_response_with_scopes_and_email() {
        let payload = URL_SAFE_NO_PAD.encode(br#"{"email":"me@corp.example","sub":"1"}"#);
        let body = format!(
            r#"{{"access_token":"at","expires_in":3599,"refresh_token":"rt",
               "scope":"openid https://www.googleapis.com/auth/calendar.readonly",
               "token_type":"Bearer","id_token":"h.{payload}.s"}}"#
        );
        let g = parse_token_response(&body).unwrap();
        assert_eq!(g.access_token, "at");
        assert_eq!(g.refresh_token.as_deref(), Some("rt"));
        assert_eq!(g.expires_in, 3599);
        assert_eq!(g.scopes.len(), 2);
        assert_eq!(g.email.as_deref(), Some("me@corp.example"));
    }

    #[test]
    fn token_errors_map_to_sanitized_kinds() {
        let err = |e: &str| parse_token_response(&format!(r#"{{"error":"{e}"}}"#)).unwrap_err();
        assert_eq!(err("invalid_grant"), GoogleError::Auth);
        assert_eq!(err("invalid_client"), GoogleError::InvalidClient);
        assert_eq!(err("weird"), GoogleError::Api(400));
        assert_eq!(
            parse_token_response("nope").unwrap_err(),
            GoogleError::Malformed
        );
        assert_eq!(
            parse_token_response("{}").unwrap_err(),
            GoogleError::Malformed
        );
        // A refresh response carries no refresh token or id_token.
        let g = parse_token_response(r#"{"access_token":"a","expires_in":10}"#).unwrap();
        assert_eq!((g.refresh_token, g.email), (None, None));
    }

    #[test]
    fn validates_client_ids() {
        assert!(valid_client_id("123-abc.apps.googleusercontent.com"));
        for bad in [
            "",
            "abc",
            ".apps.googleusercontent.com",
            "a b.apps.googleusercontent.com",
            "x/y.apps.googleusercontent.com",
        ] {
            assert!(!valid_client_id(bad), "{bad}");
        }
    }
}
