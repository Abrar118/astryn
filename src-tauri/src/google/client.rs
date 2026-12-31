//! Google HTTP: the token endpoint calls and the shared authorized JSON
//! client every Google module uses (bearer auth, 401 -> refresh once -> retry,
//! 429/5xx backoff honoring `Retry-After`, and a `nextPageToken` pager).

use std::future::Future;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::oauth::{self, TokenGrant};
use super::{CachedToken, GoogleAccountHandle, GoogleError, CLIENT_ID_KEY};

/// Backoff attempts after the first try (so up to 4 requests).
const MAX_RETRIES: u32 = 3;
const MAX_BACKOFF: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct GoogleApi {
    http: reqwest::Client,
}

impl GoogleApi {
    pub fn new() -> Result<Self, GoogleError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| GoogleError::Network)?;
        Ok(Self { http })
    }

    async fn token_request(&self, form: &[(&str, &str)]) -> Result<TokenGrant, GoogleError> {
        let resp = self
            .http
            .post(oauth::TOKEN_URL)
            .form(form)
            .send()
            .await
            .map_err(|_| GoogleError::Network)?;
        let status = resp.status();
        let body = resp.text().await.map_err(|_| GoogleError::Network)?;
        // Error bodies parse to a typed error; a non-JSON 5xx is a server fault.
        match oauth::parse_token_response(&body) {
            Err(GoogleError::Malformed) if status.is_server_error() => Err(GoogleError::Server),
            other => other,
        }
    }

    pub async fn exchange_code(
        &self,
        client_id: &str,
        client_secret: &str,
        redirect_uri: &str,
        code: &str,
        verifier: &str,
    ) -> Result<TokenGrant, GoogleError> {
        self.token_request(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("redirect_uri", redirect_uri),
            ("code_verifier", verifier),
        ])
        .await
    }

    pub async fn refresh(
        &self,
        client_id: &str,
        client_secret: &str,
        refresh_token: &str,
    ) -> Result<TokenGrant, GoogleError> {
        self.token_request(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
            ("client_secret", client_secret),
        ])
        .await
    }

    /// Best-effort revoke of a refresh or access token; failure is ignored by
    /// the caller (the local credentials are cleared regardless).
    pub async fn revoke(&self, token: &str) -> Result<(), GoogleError> {
        let resp = self
            .http
            .post(oauth::REVOKE_URL)
            .form(&[("token", token)])
            .send()
            .await
            .map_err(|_| GoogleError::Network)?;
        resp.status()
            .is_success()
            .then_some(())
            .ok_or(GoogleError::Api(resp.status().as_u16()))
    }
}

/// True for an https URL on a Google API host, so a paging link can never
/// carry the bearer token elsewhere.
pub fn is_google_api_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str()
                .is_some_and(|h| h == "googleapis.com" || h.ends_with(".googleapis.com"))
    })
}

/// What one API response means for the request loop.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// 401: the access token is bad; refresh once, then fail with `Auth`.
    Unauthorized,
    /// Transient: back off and retry; `then` is the error if retries run out.
    Backoff {
        retry_after: Option<u64>,
        then: GoogleError,
    },
    Fail(GoogleError),
}

pub fn classify(status: u16, retry_after: Option<u64>, body: &str) -> Verdict {
    match status {
        200..=299 => Verdict::Ok,
        401 => Verdict::Unauthorized,
        // Calendar reports quota exhaustion as 403 with a rate-limit reason.
        403 if body.contains("ateLimitExceeded") || body.contains("quotaExceeded") => {
            Verdict::Backoff {
                retry_after,
                then: GoogleError::RateLimited(retry_after),
            }
        }
        403 => Verdict::Fail(GoogleError::Forbidden),
        404 => Verdict::Fail(GoogleError::NotFound),
        410 => Verdict::Fail(GoogleError::Gone),
        429 => Verdict::Backoff {
            retry_after,
            then: GoogleError::RateLimited(retry_after),
        },
        500..=599 => Verdict::Backoff {
            retry_after,
            then: GoogleError::Server,
        },
        other => Verdict::Fail(GoogleError::Api(other)),
    }
}

/// `Retry-After` when Google sent one, else 1s, 2s, 4s; never above 30s.
pub fn retry_delay(attempt: u32, retry_after: Option<u64>) -> Duration {
    let d = match retry_after {
        Some(s) => Duration::from_secs(s),
        None => Duration::from_secs(1u64 << attempt.min(5)),
    };
    d.min(MAX_BACKOFF)
}

/// One page-walk result. `next_sync_token` is only present when every page was
/// read (a truncated walk must not store a sync token).
#[derive(Debug, Default, PartialEq)]
pub struct Paged {
    pub items: Vec<Value>,
    pub next_sync_token: Option<String>,
    pub truncated: bool,
}

/// Follow `nextPageToken` through `fetch(page_token)`, collecting `items_key`
/// arrays, for at most `max_pages` requests.
pub async fn paginate<F, Fut>(
    items_key: &str,
    max_pages: usize,
    mut fetch: F,
) -> Result<Paged, GoogleError>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    let mut out = Paged::default();
    let mut token: Option<String> = None;
    for _ in 0..max_pages {
        let page = fetch(token.take()).await?;
        if let Some(items) = page.get(items_key).and_then(|i| i.as_array()) {
            out.items.extend(items.iter().cloned());
        }
        let next = page
            .get("nextPageToken")
            .and_then(|t| t.as_str())
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        match next {
            Some(n) => token = Some(n),
            None => {
                out.next_sync_token = page
                    .get("nextSyncToken")
                    .and_then(|t| t.as_str())
                    .map(str::to_string);
                return Ok(out);
            }
        }
    }
    out.truncated = true;
    Ok(out)
}

impl GoogleAccountHandle {
    /// The OAuth client ID (a setting) and secret (keychain).
    async fn client_config(&self) -> Result<(String, String), GoogleError> {
        let id = crate::db::load_setting(&self.pool, CLIENT_ID_KEY)
            .await
            .map_err(|_| GoogleError::NotConfigured)?
            .filter(|s| !s.is_empty())
            .ok_or(GoogleError::NotConfigured)?;
        let creds = self.creds.clone();
        let secret = tokio::task::spawn_blocking(move || creds.client_secret())
            .await
            .map_err(|_| GoogleError::NotConfigured)?
            .map_err(|_| GoogleError::NotConfigured)?
            .ok_or(GoogleError::NotConfigured)?;
        Ok((id, secret))
    }

    /// A valid access token for this account, refreshing it (once, shared by
    /// all concurrent callers of this account) when missing or near expiry. A
    /// rotated refresh token is stored under this account only.
    pub async fn access_token(&self) -> Result<String, GoogleError> {
        let mut slot = self.token.lock().await;
        if let Some(t) = slot.as_ref().filter(|t| t.fresh(Instant::now())) {
            return Ok(t.token.clone());
        }
        let (client_id, client_secret) = self.client_config().await?;
        let creds = self.creds.clone();
        let account_id = self.account_id.clone();
        let refresh = tokio::task::spawn_blocking(move || creds.refresh_token(&account_id))
            .await
            .map_err(|_| GoogleError::NotConfigured)?
            .map_err(|_| GoogleError::NotConfigured)?
            .ok_or(GoogleError::NotConfigured)?;
        let grant = self
            .api
            .refresh(&client_id, &client_secret, &refresh)
            .await?;
        if let Some(rotated) = grant.refresh_token.clone() {
            let creds = self.creds.clone();
            let account_id = self.account_id.clone();
            let _ = tokio::task::spawn_blocking(move || {
                creds.save_refresh_token(&account_id, &rotated)
            })
            .await;
        }
        let token = grant.access_token.clone();
        *slot = Some(CachedToken::new(
            grant.access_token,
            grant.expires_in,
            Instant::now(),
        ));
        Ok(token)
    }

    /// Drop the cached token if it is still `stale` (another caller may have
    /// already replaced it).
    async fn invalidate(&self, stale: &str) {
        let mut slot = self.token.lock().await;
        if slot.as_ref().is_some_and(|t| t.token == stale) {
            *slot = None;
        }
    }

    /// GET a Google API URL as JSON with the account's access token.
    pub async fn get_json(&self, url: &str) -> Result<Value, GoogleError> {
        let text = self.request_body(reqwest::Method::GET, url, None).await?;
        serde_json::from_str(&text).map_err(|_| GoogleError::Malformed)
    }

    /// POST/PATCH/DELETE a Google API URL with an optional JSON body. A body-less
    /// success (204) is `Value::Null`.
    pub async fn send_json(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Value, GoogleError> {
        let text = self.request_body(method, url, body).await?;
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|_| GoogleError::Malformed)
    }

    /// GET a Google API URL as text (an export or media download), cut to
    /// `max_bytes`. The flag says whether it was cut.
    pub async fn get_text(
        &self,
        url: &str,
        max_bytes: usize,
    ) -> Result<(String, bool), GoogleError> {
        let body = self.request_body(reqwest::Method::GET, url, None).await?;
        Ok(cap_text(body, max_bytes))
    }

    /// The shared request loop (401 -> refresh once, 429/5xx backoff).
    async fn request_body(
        &self,
        method: reqwest::Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<String, GoogleError> {
        if !is_google_api_url(url) {
            return Err(GoogleError::Malformed);
        }
        let mut refreshed = false;
        let mut attempt = 0u32;
        loop {
            let token = self.access_token().await?;
            let mut req = self
                .api
                .http
                .request(method.clone(), url)
                .bearer_auth(&token);
            if let Some(b) = body {
                req = req.json(b);
            }
            let resp = req.send().await.map_err(|_| GoogleError::Network)?;
            let status = resp.status().as_u16();
            let retry_after = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok());
            let text = resp.text().await.map_err(|_| GoogleError::Network)?;
            match classify(status, retry_after, &text) {
                Verdict::Ok => return Ok(text),
                Verdict::Unauthorized if !refreshed => {
                    refreshed = true;
                    self.invalidate(&token).await;
                }
                Verdict::Unauthorized => return Err(GoogleError::Auth),
                Verdict::Backoff { retry_after, then } => {
                    // A POST that hit a server error may have been applied;
                    // only a rate limit (not processed) is safe to repeat.
                    let repeatable = method != reqwest::Method::POST
                        || matches!(then, GoogleError::RateLimited(_));
                    if !repeatable || attempt >= MAX_RETRIES {
                        return Err(then);
                    }
                    tokio::time::sleep(retry_delay(attempt, retry_after)).await;
                    attempt += 1;
                }
                Verdict::Fail(e) => return Err(e),
            }
        }
    }
}

/// Cut `text` to at most `max_bytes` on a character boundary.
pub fn cap_text(mut text: String, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_is_cut_on_a_character_boundary() {
        assert_eq!(cap_text("abc".into(), 3), ("abc".to_string(), false));
        // "é" is two bytes: a cut inside it backs up to the boundary.
        assert_eq!(cap_text("aé".into(), 2), ("a".to_string(), true));
    }

    #[test]
    fn classifies_statuses() {
        assert_eq!(classify(200, None, ""), Verdict::Ok);
        assert_eq!(classify(401, None, ""), Verdict::Unauthorized);
        assert_eq!(
            classify(403, None, "{}"),
            Verdict::Fail(GoogleError::Forbidden)
        );
        assert_eq!(
            classify(404, None, ""),
            Verdict::Fail(GoogleError::NotFound)
        );
        assert_eq!(classify(410, None, ""), Verdict::Fail(GoogleError::Gone));
        assert_eq!(
            classify(429, Some(7), ""),
            Verdict::Backoff {
                retry_after: Some(7),
                then: GoogleError::RateLimited(Some(7))
            }
        );
        assert!(matches!(
            classify(503, None, ""),
            Verdict::Backoff {
                then: GoogleError::Server,
                ..
            }
        ));
        assert!(matches!(
            classify(
                403,
                None,
                r#"{"error":{"errors":[{"reason":"userRateLimitExceeded"}]}}"#
            ),
            Verdict::Backoff {
                then: GoogleError::RateLimited(_),
                ..
            }
        ));
        assert_eq!(
            classify(400, None, ""),
            Verdict::Fail(GoogleError::Api(400))
        );
    }

    #[test]
    fn backoff_honors_retry_after_and_caps() {
        assert_eq!(retry_delay(0, None), Duration::from_secs(1));
        assert_eq!(retry_delay(2, None), Duration::from_secs(4));
        assert_eq!(retry_delay(0, Some(9)), Duration::from_secs(9));
        assert_eq!(retry_delay(0, Some(3600)), MAX_BACKOFF);
    }

    #[test]
    fn only_google_api_https_urls_get_the_token() {
        assert!(is_google_api_url(
            "https://www.googleapis.com/calendar/v3/x"
        ));
        assert!(!is_google_api_url("http://www.googleapis.com/x"));
        assert!(!is_google_api_url(
            "https://evil.example/www.googleapis.com"
        ));
        assert!(!is_google_api_url("https://googleapis.com.evil.example/x"));
    }

    #[tokio::test]
    async fn paginates_until_no_next_page_token_and_keeps_the_sync_token() {
        let pages = vec![
            json!({"items":[1,2],"nextPageToken":"p2"}),
            json!({"items":[3],"nextSyncToken":"sync"}),
        ];
        let mut seen = Vec::new();
        let mut it = pages.into_iter();
        let paged = paginate("items", 10, |t| {
            seen.push(t);
            let page = it.next().unwrap();
            async move { Ok(page) }
        })
        .await
        .unwrap();
        assert_eq!(paged.items, vec![json!(1), json!(2), json!(3)]);
        assert_eq!(paged.next_sync_token.as_deref(), Some("sync"));
        assert!(!paged.truncated);
        assert_eq!(seen, vec![None, Some("p2".to_string())]);
    }

    #[tokio::test]
    async fn a_truncated_walk_has_no_sync_token() {
        let paged = paginate("items", 2, |_| async {
            Ok(json!({"items":[1],"nextPageToken":"more","nextSyncToken":"x"}))
        })
        .await
        .unwrap();
        assert_eq!(paged.items.len(), 2);
        assert!(paged.truncated);
        assert_eq!(paged.next_sync_token, None);
    }
}
