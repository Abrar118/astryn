//! Content-free Web Push delivery signed with a P-256 VAPID key.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH};
use reqwest::{Client, StatusCode, Url};
use time::OffsetDateTime;

use crate::secrets::SecretStore;

pub const KEY_ACCOUNT: &str = "phone_vapid_key";

const MAX_ENDPOINT_CHARS: usize = 1000;
const JWT_HEADER: &str = r#"{"typ":"JWT","alg":"ES256"}"#;
const JWT_TTL: time::Duration = time::Duration::hours(12);
const VAPID_SUBJECT: &str = "https://github.com/Abrar118/astryn";
const PUSH_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(60);
const PUSH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const PUSH_TTL_HEADER: &str = "3600";
const PUSH_URGENCY: &str = "normal";

pub struct Vapid {
    signing_key: SigningKey,
}

impl Vapid {
    /// Returns the uncompressed 65-byte P-256 public key as unpadded base64url.
    pub fn public_key(&self) -> String {
        let point = self.signing_key.verifying_key().to_encoded_point(false);
        URL_SAFE_NO_PAD.encode(point.as_bytes())
    }

    /// Builds an ES256 VAPID JWT scoped to the origin of `endpoint`.
    pub fn jwt(&self, endpoint: &Url, now: OffsetDateTime) -> String {
        let claims = serde_json::json!({
            "aud": endpoint.origin().ascii_serialization(),
            "exp": (now + JWT_TTL).unix_timestamp(),
            "sub": VAPID_SUBJECT,
        });
        let header_b64 = URL_SAFE_NO_PAD.encode(JWT_HEADER.as_bytes());
        let claims_b64 = URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
        let signing_input = format!("{header_b64}.{claims_b64}");
        let signature: Signature = self.signing_key.sign(signing_input.as_bytes());
        let sig_b64 = URL_SAFE_NO_PAD.encode(signature.to_bytes().as_slice());
        format!("{signing_input}.{sig_b64}")
    }
}

/// Loads the VAPID key from the keychain, creating and storing one if absent.
///
/// An unreadable stored value returns an error instead of being replaced.
pub async fn load_or_create(store: Arc<dyn SecretStore>) -> Result<Vapid, String> {
    tokio::task::spawn_blocking(move || load_or_create_sync(store.as_ref()))
        .await
        .map_err(|_| "push key task failed".to_string())?
}

fn load_or_create_sync(store: &dyn SecretStore) -> Result<Vapid, String> {
    match store
        .get(KEY_ACCOUNT)
        .map_err(|_| "push key unavailable".to_string())?
    {
        Some(encoded) => parse_key(&encoded),
        None => {
            let vapid = generate_key()?;
            let encoded = URL_SAFE_NO_PAD.encode(vapid.signing_key.to_bytes().as_slice());
            store
                .set(KEY_ACCOUNT, &encoded)
                .map_err(|_| "push key unavailable".to_string())?;
            Ok(vapid)
        }
    }
}

fn parse_key(encoded: &str) -> Result<Vapid, String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| "stored push key is invalid".to_string())?;
    if bytes.len() != 32 {
        return Err("stored push key is invalid".to_string());
    }
    let signing_key =
        SigningKey::from_slice(&bytes).map_err(|_| "stored push key is invalid".to_string())?;
    Ok(Vapid { signing_key })
}

fn generate_key() -> Result<Vapid, String> {
    let mut raw = [0u8; 32];
    loop {
        getrandom::fill(&mut raw).map_err(|_| "push key generation failed".to_string())?;
        if let Ok(signing_key) = SigningKey::from_slice(&raw) {
            return Ok(Vapid { signing_key });
        }
    }
}

/// Validates a Web Push endpoint URL (Apple, FCM, or Mozilla).
pub fn valid_endpoint(raw: &str) -> Option<Url> {
    if raw.chars().count() > MAX_ENDPOINT_CHARS {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.as_str().chars().count() > MAX_ENDPOINT_CHARS {
        return None;
    }
    if url.scheme() != "https" {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    if url.port().is_some() {
        return None;
    }
    if url.fragment().is_some() {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if !allowed_host(&host) {
        return None;
    }
    Some(url)
}

fn allowed_host(host: &str) -> bool {
    if matches!(
        host,
        "web.push.apple.com" | "fcm.googleapis.com" | "updates.push.services.mozilla.com"
    ) {
        return true;
    }
    match host.strip_suffix(".push.apple.com") {
        Some(prefix) => !prefix.is_empty() && !prefix.ends_with('.'),
        None => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    Ok,
    Skipped,
    Gone,
    Failed,
}

pub struct Pusher {
    http: Client,
    last: Mutex<HashMap<i64, Instant>>,
}

impl Pusher {
    pub fn new() -> Result<Self, String> {
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(PUSH_TIMEOUT)
            .build()
            .map_err(|_| "push client unavailable".to_string())?;
        Ok(Self {
            http,
            last: Mutex::new(HashMap::new()),
        })
    }

    /// Sends an empty wake-up push after validating the endpoint and cooldown.
    pub async fn send(&self, vapid: &Vapid, session_id: i64, endpoint: &str, now: Instant) -> Sent {
        let Some(url) = valid_endpoint(endpoint) else {
            return Sent::Failed;
        };
        self.send_checked(
            vapid,
            session_id,
            url.clone(),
            &url,
            now,
            OffsetDateTime::now_utc(),
        )
        .await
    }

    async fn send_checked(
        &self,
        vapid: &Vapid,
        session_id: i64,
        url: Url,
        audience: &Url,
        now: Instant,
        jwt_now: OffsetDateTime,
    ) -> Sent {
        {
            let guard = self.last.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = guard.get(&session_id) {
                if now.saturating_duration_since(*prev) < PUSH_COOLDOWN {
                    return Sent::Skipped;
                }
            }
        }
        let sent = self.post(url, vapid, audience, jwt_now).await;
        if sent == Sent::Ok {
            let mut guard = self.last.lock().unwrap_or_else(|e| e.into_inner());
            guard.insert(session_id, now);
        }
        sent
    }

    /// Sends the raw empty POST request. Callers must validate `url` first.
    async fn post(&self, url: Url, vapid: &Vapid, audience: &Url, now: OffsetDateTime) -> Sent {
        let token = vapid.jwt(audience, now);
        let auth = format!("vapid t={token}, k={}", vapid.public_key());
        let res = self
            .http
            .post(url)
            .header(AUTHORIZATION, auth)
            .header("TTL", PUSH_TTL_HEADER)
            .header("Urgency", PUSH_URGENCY)
            .header(CONTENT_LENGTH, "0")
            .body(Vec::<u8>::new())
            .send()
            .await;
        let Ok(resp) = res else {
            return Sent::Failed;
        };
        let status = resp.status();
        if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
            Sent::Gone
        } else if status.is_success() {
            Sent::Ok
        } else {
            Sent::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::VerifyingKey;
    use time::macros::datetime;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;
    use crate::secrets::fake::FakeSecretStore;

    struct CapturedRequest {
        method: String,
        path: String,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    async fn spawn_server(
        statuses: Vec<&'static str>,
    ) -> (Url, tokio::task::JoinHandle<Vec<CapturedRequest>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = Url::parse(&format!("http://{addr}/push")).unwrap();
        let handle = tokio::spawn(async move {
            let mut captured = Vec::new();
            for status in statuses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let req = read_http_request(&mut stream).await;
                let response =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                stream.write_all(response.as_bytes()).await.unwrap();
                let _ = stream.shutdown().await;
                captured.push(req);
            }
            captured
        });
        (url, handle)
    }

    async fn read_http_request(stream: &mut TcpStream) -> CapturedRequest {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = stream.read(&mut chunk).await.unwrap();
            assert!(n > 0, "client closed before end of headers");
            buf.extend_from_slice(&chunk[..n]);
        };

        let head = String::from_utf8(buf[..header_end - 4].to_vec()).unwrap();
        let mut lines = head.split("\r\n");
        let request_line = lines.next().unwrap();
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap().to_string();
        let path = parts.next().unwrap().to_string();

        let mut headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }

        let content_len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = buf[header_end..].to_vec();
        while body.len() < content_len {
            let n = stream.read(&mut chunk).await.unwrap();
            assert!(n > 0, "client closed before full body");
            body.extend_from_slice(&chunk[..n]);
        }

        CapturedRequest {
            method,
            path,
            headers,
            body,
        }
    }

    fn verify_jwt(token: &str, vapid: &Vapid, expected_aud: &str, now: OffsetDateTime) {
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);

        let header_bytes = URL_SAFE_NO_PAD.decode(parts[0]).unwrap();
        assert_eq!(
            std::str::from_utf8(&header_bytes).unwrap(),
            r#"{"typ":"JWT","alg":"ES256"}"#
        );

        let claims_bytes = URL_SAFE_NO_PAD.decode(parts[1]).unwrap();
        let claims: serde_json::Value = serde_json::from_slice(&claims_bytes).unwrap();
        assert_eq!(claims["aud"], expected_aud);
        assert_eq!(claims["exp"], (now + JWT_TTL).unix_timestamp());
        assert_eq!(claims["sub"], VAPID_SUBJECT);

        let pub_bytes = URL_SAFE_NO_PAD.decode(vapid.public_key()).unwrap();
        assert_eq!(pub_bytes.len(), 65);
        assert_eq!(pub_bytes[0], 0x04);
        let verifying_key = VerifyingKey::from_sec1_bytes(&pub_bytes).unwrap();

        let sig_bytes = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        assert_eq!(sig_bytes.len(), 64);
        let sig = Signature::from_slice(&sig_bytes).unwrap();

        let signed = format!("{}.{}", parts[0], parts[1]);
        verifying_key.verify(signed.as_bytes(), &sig).unwrap();
    }

    #[test]
    fn valid_endpoint_accepts_and_refuses_expected_urls() {
        let refused = [
            "https://web.push.apple.com.evil.com",
            "https://evilpush.apple.com",
            "http://web.push.apple.com",
            "https://web.push.apple.com:8443",
            "https://u@web.push.apple.com",
            "https://:p@web.push.apple.com/abc",
            "https://17.188.142.1/abc",
            "https://[::1]/abc",
            "https://web.push.apple.com/abc#frag",
            "https://.push.apple.com/abc",
            "https://fcm.googleapis.com.evil.com/abc",
            "https://evil-fcm.googleapis.com/abc",
            "https://x.fcm.googleapis.com/abc",
            "http://fcm.googleapis.com/fcm/send/abc",
            "https://updates.push.services.mozilla.com.evil.com/abc",
            "https://x.updates.push.services.mozilla.com/abc",
            "http://updates.push.services.mozilla.com/wpush/v2/abc",
        ];
        for url in refused {
            assert!(valid_endpoint(url).is_none(), "expected refusal: {url}");
        }

        let base = "https://web.push.apple.com/";
        let too_long = format!("{base}{}", "a".repeat(MAX_ENDPOINT_CHARS - base.len() + 1));
        assert!(valid_endpoint(&too_long).is_none());
        let at_limit = format!("{base}{}", "a".repeat(MAX_ENDPOINT_CHARS - base.len()));
        assert!(valid_endpoint(&at_limit).is_some());

        let accepted = [
            "https://web.push.apple.com/abc",
            "https://api.push.apple.com/x",
            "https://web.push.apple.com:443/abc",
            "https://fcm.googleapis.com/fcm/send/abc",
            "https://updates.push.services.mozilla.com/wpush/v2/abc",
        ];
        for url in accepted {
            assert!(valid_endpoint(url).is_some(), "expected acceptance: {url}");
        }
    }

    #[tokio::test]
    async fn jwt_decodes_has_expected_claims_and_verifies() {
        let store = Arc::new(FakeSecretStore::default());
        let vapid = load_or_create(store).await.unwrap();
        let endpoint = Url::parse("https://web.push.apple.com/subscription/1").unwrap();
        let now = datetime!(2026-12-30 12:00:00 UTC);

        let token = vapid.jwt(&endpoint, now);
        verify_jwt(&token, &vapid, "https://web.push.apple.com", now);
    }

    #[tokio::test]
    async fn key_is_created_once_and_loaded_again() {
        let store = Arc::new(FakeSecretStore::default());
        let store_trait: Arc<dyn SecretStore> = store.clone();

        let first = load_or_create(Arc::clone(&store_trait)).await.unwrap();
        let stored = store.get(KEY_ACCOUNT).unwrap().unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(&stored).unwrap().len(), 32);

        let second = load_or_create(store_trait).await.unwrap();
        assert_eq!(first.public_key(), second.public_key());
        assert_eq!(
            store.get(KEY_ACCOUNT).unwrap().as_deref(),
            Some(stored.as_str())
        );
    }

    #[tokio::test]
    async fn broken_stored_key_returns_error_without_replacing_it() {
        let zero_key = URL_SAFE_NO_PAD.encode([0u8; 32]);
        for bad in ["", "not-valid-base64!!!", "AAAA", zero_key.as_str()] {
            let store = Arc::new(FakeSecretStore::default());
            store.set(KEY_ACCOUNT, bad).unwrap();
            let store_trait: Arc<dyn SecretStore> = store.clone();

            assert!(load_or_create(store_trait).await.is_err());
            assert_eq!(store.get(KEY_ACCOUNT).unwrap().as_deref(), Some(bad));
        }
    }

    #[tokio::test]
    async fn post_sends_empty_body_and_expected_headers() {
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        let vapid = load_or_create(store).await.unwrap();
        let pusher = Pusher::new().unwrap();
        let (url, server) = spawn_server(vec!["201 Created"]).await;
        let now = datetime!(2026-12-30 12:00:00 UTC);

        let sent = pusher.post(url.clone(), &vapid, &url, now).await;
        assert_eq!(sent, Sent::Ok);

        let reqs = server.await.unwrap();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/push");
        assert!(req.body.is_empty());
        assert_eq!(
            req.headers.get("content-length").map(String::as_str),
            Some("0")
        );
        assert_eq!(req.headers.get("ttl").map(String::as_str), Some("3600"));
        assert_eq!(
            req.headers.get("urgency").map(String::as_str),
            Some("normal")
        );

        let auth = req.headers.get("authorization").unwrap();
        let rest = auth.strip_prefix("vapid t=").unwrap();
        let (jwt, key) = rest.split_once(", k=").unwrap();
        assert_eq!(key, vapid.public_key());
        verify_jwt(jwt, &vapid, &url.origin().ascii_serialization(), now);
    }

    #[tokio::test]
    async fn gone_returned_for_410_and_404() {
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        let vapid = load_or_create(store).await.unwrap();
        let pusher = Pusher::new().unwrap();
        let (url, server) = spawn_server(vec!["410 Gone", "404 Not Found"]).await;
        let now = datetime!(2026-12-30 12:00:00 UTC);

        assert_eq!(
            pusher.post(url.clone(), &vapid, &url, now).await,
            Sent::Gone
        );
        assert_eq!(
            pusher.post(url.clone(), &vapid, &url, now).await,
            Sent::Gone
        );
        assert_eq!(server.await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn cooldown_skips_within_minute_but_not_after_failure() {
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        let vapid = load_or_create(store).await.unwrap();
        let pusher = Pusher::new().unwrap();
        let (url, server) = spawn_server(vec![
            "500 Internal Server Error",
            "201 Created",
            "201 Created",
        ])
        .await;
        let start = Instant::now();
        let jwt_now = datetime!(2026-12-30 12:00:00 UTC);

        // First call fails; cooldown must not block the retry right after.
        assert_eq!(
            pusher
                .send_checked(&vapid, 7, url.clone(), &url, start, jwt_now)
                .await,
            Sent::Failed
        );
        let retry_at = start + std::time::Duration::from_secs(1);
        assert_eq!(
            pusher
                .send_checked(&vapid, 7, url.clone(), &url, retry_at, jwt_now)
                .await,
            Sent::Ok
        );
        assert_eq!(
            pusher
                .send_checked(
                    &vapid,
                    7,
                    url.clone(),
                    &url,
                    retry_at + std::time::Duration::from_secs(59),
                    jwt_now,
                )
                .await,
            Sent::Skipped
        );
        assert_eq!(
            pusher
                .send_checked(
                    &vapid,
                    7,
                    url.clone(),
                    &url,
                    retry_at + std::time::Duration::from_secs(60),
                    jwt_now,
                )
                .await,
            Sent::Ok
        );
        assert_eq!(server.await.unwrap().len(), 3);

        // Public `send` always validates the endpoint and refuses local HTTP.
        assert_eq!(
            pusher.send(&vapid, 8, url.as_str(), start).await,
            Sent::Failed
        );
    }
}
