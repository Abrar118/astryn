//! Multi-account Google foundation. One shared OAuth client (the user's own
//! Cloud OAuth desktop client, loopback PKCE) serves any number of Google
//! accounts; each account has its own refresh token in the OS keychain, its own
//! in-memory access-token handle (`GoogleAccountHandle`), its own granted
//! scopes, and the set of Google services it serves.
//!
//! - `oauth`: PKCE, state, loopback callback, token parsing (pure + loopback).
//! - `client`: token endpoint calls and the per-account authorized JSON client
//!   (401 -> refresh once -> retry, 429/5xx backoff, pagination helper).
//! - `scopes`: module -> scopes table and per-account reconnect rules.
//! - `calendar`: Google Calendar parsing and sync planning.
//! - `tasks`: Google Tasks parsing, request bodies and URL building.
//! - `chat`, `gmail`, `classroom`: Google Chat, Gmail and Classroom parsing and URL building (read-only).
//!
//! The client secret and per-account refresh tokens live only in the OS
//! keychain (`google_client_secret`, `google_refresh_token` for `default`,
//! `google_refresh_token.<id>` for every other account); access tokens live in
//! memory with their expiry and are never persisted or returned to TypeScript.

pub mod calendar;
pub mod calendar_edit;
pub mod chat;
pub mod chat_send;
pub mod classroom;
pub mod client;
pub mod drive;
pub mod gmail;
pub mod gmail_attachments;
pub mod gmail_body;
pub mod gmail_send;
pub mod oauth;
pub mod scopes;
pub mod tasks;

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sqlx::SqlitePool;
use tokio::sync::{Mutex, Notify};

use crate::secrets::{SecretError, SecretStore};

pub const CLIENT_SECRET_ACCOUNT: &str = "google_client_secret";
pub const REFRESH_TOKEN_ACCOUNT: &str = "google_refresh_token";
pub const DEFAULT_ACCOUNT_ID: &str = "default";
pub const CLIENT_ID_KEY: &str = "google_client_id";

/// Keychain account name for one Google account's refresh token.
/// Account `default` keeps the pre-existing `google_refresh_token` entry;
/// every other account uses `google_refresh_token.<id>`.
pub fn refresh_token_account(account_id: &str) -> String {
    if account_id == DEFAULT_ACCOUNT_ID {
        REFRESH_TOKEN_ACCOUNT.to_string()
    } else {
        format!("{REFRESH_TOKEN_ACCOUNT}.{account_id}")
    }
}

/// Account ids are lowercase ASCII alphanumeric (`[a-z0-9]`), including `default`.
pub fn valid_account_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Generate a fresh random `[a-z0-9]` account id (16 chars, ~82 bits).
pub fn new_account_id() -> Result<String, GoogleError> {
    const ALPHABET: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    const LEN: usize = 16;
    let mut out = String::with_capacity(LEN);
    let mut buf = [0u8; 32];
    while out.len() < LEN {
        getrandom::fill(&mut buf).map_err(|_| GoogleError::SignInFailed)?;
        for &b in &buf {
            // 252 = 36 * 7: reject 252..=255 for uniform sampling.
            if b < 252 {
                out.push(ALPHABET[(b % 36) as usize] as char);
                if out.len() == LEN {
                    break;
                }
            }
        }
    }
    Ok(out)
}

/// Attach `authuser=<email>` (URL-encoded) to a Google web URL when an email is
/// known, replacing any existing `authuser` query parameter while keeping the
/// fragment intact.
pub fn with_authuser(raw_url: &str, email: Option<&str>) -> String {
    let Some(email) = email
        .map(str::trim)
        .filter(|e| !e.is_empty() && !e.chars().any(|c| c.is_control()))
    else {
        return raw_url.to_string();
    };
    let Ok(mut url) = reqwest::Url::parse(raw_url) else {
        return raw_url.to_string();
    };
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "authuser")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut q = url.query_pairs_mut();
        q.clear();
        for (k, v) in pairs {
            q.append_pair(&k, &v);
        }
        q.append_pair("authuser", email);
    }
    url.to_string()
}

/// Sanitized failure kinds. Raw Google responses (which can echo ids, emails
/// and request details) are classified in `client` and never kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GoogleError {
    #[error("network error")]
    Network,
    /// The grant is dead or revoked: the user must sign in again.
    #[error("authentication failed")]
    Auth,
    /// Google rejected the user's OAuth client ID/secret.
    #[error("invalid client")]
    InvalidClient,
    #[error("forbidden")]
    Forbidden,
    #[error("not found")]
    NotFound,
    /// 410: an incremental sync token expired.
    #[error("gone")]
    Gone,
    #[error("rate limited")]
    RateLimited(Option<u64>),
    #[error("server error")]
    Server,
    #[error("malformed response")]
    Malformed,
    #[error("api error: {0}")]
    Api(u16),
    #[error("not configured")]
    NotConfigured,
    #[error("sign-in did not complete")]
    SignInFailed,
}

/// Where the long-lived secrets live. Blocking (keychain): call off the async
/// executor. A seam like `SlackCredentialProvider`.
pub trait GoogleCredentialProvider: Send + Sync {
    fn client_secret(&self) -> Result<Option<String>, SecretError>;
    fn save_client_secret(&self, secret: &str) -> Result<(), SecretError>;
    fn refresh_token(&self, account_id: &str) -> Result<Option<String>, SecretError>;
    fn save_refresh_token(&self, account_id: &str, token: &str) -> Result<(), SecretError>;
    /// Forget one signed-in account (refresh token) while keeping the client
    /// secret and every other account.
    fn clear_account(&self, account_id: &str) -> Result<(), SecretError>;
}

pub struct KeychainGoogleCredentials {
    store: Arc<dyn SecretStore>,
}

impl KeychainGoogleCredentials {
    pub fn new(store: Arc<dyn SecretStore>) -> Self {
        Self { store }
    }
}

impl GoogleCredentialProvider for KeychainGoogleCredentials {
    fn client_secret(&self) -> Result<Option<String>, SecretError> {
        self.store.get(CLIENT_SECRET_ACCOUNT)
    }
    fn save_client_secret(&self, secret: &str) -> Result<(), SecretError> {
        self.store.set(CLIENT_SECRET_ACCOUNT, secret)
    }
    fn refresh_token(&self, account_id: &str) -> Result<Option<String>, SecretError> {
        self.store.get(&refresh_token_account(account_id))
    }
    fn save_refresh_token(&self, account_id: &str, token: &str) -> Result<(), SecretError> {
        self.store.set(&refresh_token_account(account_id), token)
    }
    fn clear_account(&self, account_id: &str) -> Result<(), SecretError> {
        self.store.delete(&refresh_token_account(account_id))
    }
}

/// An access token kept in memory only.
#[derive(Debug, Clone)]
pub struct CachedToken {
    pub token: String,
    pub expires_at: Instant,
}

/// Refresh slightly early so a token never expires mid-request.
const EXPIRY_SKEW: Duration = Duration::from_secs(60);

impl CachedToken {
    pub fn new(token: String, expires_in: u64, now: Instant) -> Self {
        let ttl = Duration::from_secs(expires_in).saturating_sub(EXPIRY_SKEW);
        Self {
            token,
            expires_at: now + ttl,
        }
    }
    pub fn fresh(&self, now: Instant) -> bool {
        now < self.expires_at
    }
}

/// Per-account API handle: owns that account's access-token slot and
/// single-flight refresh, so one account's token can never be used for another
/// account's requests.
pub struct GoogleAccountHandle {
    pub account_id: String,
    pub(crate) creds: Arc<dyn GoogleCredentialProvider>,
    pub(crate) api: client::GoogleApi,
    pub(crate) pool: SqlitePool,
    /// The cached access token for this account. Held across a refresh so
    /// concurrent callers for the same account share one refresh.
    pub token: Mutex<Option<CachedToken>>,
}

impl GoogleAccountHandle {
    pub fn new(
        account_id: String,
        creds: Arc<dyn GoogleCredentialProvider>,
        api: client::GoogleApi,
        pool: SqlitePool,
    ) -> Self {
        Self {
            account_id,
            creds,
            api,
            pool,
            token: Mutex::new(None),
        }
    }
}

/// Shared Google state held as one `AppState` field: OAuth client config,
/// per-account token handles, browser sign-in cancellation, and per-service
/// sync locks/generations.
pub struct GoogleState {
    pub creds: Arc<dyn GoogleCredentialProvider>,
    pub api: client::GoogleApi,
    pub pool: SqlitePool,
    /// Per-account API handles keyed by account id. The std mutex is never held
    /// across an await.
    handles: std::sync::Mutex<HashMap<String, Arc<GoogleAccountHandle>>>,
    /// Serializes account mutations (client config, completing sign-in, sign-out, service moves).
    pub lock: Mutex<()>,
    /// Bumped by sign-in, sign-out, service reassignment and client changes.
    pub generation: AtomicU64,
    /// Wakes the in-progress browser sign-in so it can be cancelled.
    pub sign_in: Mutex<Option<Arc<Notify>>>,
    /// Serializes Google Calendar syncs and selection changes.
    pub calendar_lock: Mutex<()>,
    /// Bumped by every calendar cache wipe or module disable; guards late writes.
    pub calendar_generation: AtomicU64,
    /// Serializes Google Tasks syncs and writes (the cache is the offline copy
    /// of a remote source of truth).
    pub tasks_lock: Mutex<()>,
    /// Bumped by every Google Tasks cache wipe, account move or module disable; guards late writes.
    pub tasks_generation: AtomicU64,
    /// Serializes Google Drive source checks and syncs.
    pub drive_lock: Mutex<()>,
    /// Bumped by every Drive cache wipe or module disable; guards late writes.
    pub drive_generation: AtomicU64,
    /// Serializes Google Chat syncs.
    pub chat_lock: Mutex<()>,
    /// Bumped by every Chat cache wipe, account move or module disable; guards late writes.
    pub chat_generation: AtomicU64,
    /// Serializes Gmail syncs.
    pub gmail_lock: Mutex<()>,
    /// Bumped by every Gmail cache wipe or module disable; guards late writes.
    pub gmail_generation: AtomicU64,
}

impl GoogleState {
    pub fn new(
        creds: Arc<dyn GoogleCredentialProvider>,
        api: client::GoogleApi,
        pool: SqlitePool,
    ) -> Self {
        Self {
            creds,
            api,
            pool,
            handles: std::sync::Mutex::new(HashMap::new()),
            lock: Mutex::new(()),
            generation: AtomicU64::new(0),
            sign_in: Mutex::new(None),
            calendar_lock: Mutex::new(()),
            calendar_generation: AtomicU64::new(0),
            tasks_lock: Mutex::new(()),
            tasks_generation: AtomicU64::new(0),
            drive_lock: Mutex::new(()),
            drive_generation: AtomicU64::new(0),
            chat_lock: Mutex::new(()),
            chat_generation: AtomicU64::new(0),
            gmail_lock: Mutex::new(()),
            gmail_generation: AtomicU64::new(0),
        }
    }

    /// The per-account API handle for `account_id`, created on first use.
    pub fn account(&self, account_id: &str) -> Arc<GoogleAccountHandle> {
        let mut map = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(account_id.to_string())
            .or_insert_with(|| {
                Arc::new(GoogleAccountHandle::new(
                    account_id.to_string(),
                    self.creds.clone(),
                    self.api.clone(),
                    self.pool.clone(),
                ))
            })
            .clone()
    }

    /// Store a freshly minted access token in `account_id`'s handle.
    pub async fn set_account_token(&self, account_id: &str, token: CachedToken) {
        let handle = self.account(account_id);
        *handle.token.lock().await = Some(token);
    }

    /// Forget `account_id`'s cached access token and drop its handle from the map.
    pub async fn drop_account_handle(&self, account_id: &str) {
        let removed = self
            .handles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(account_id);
        if let Some(handle) = removed {
            *handle.token.lock().await = None;
        }
    }

    /// Clear every account's cached access token (e.g. after changing the client secret).
    pub async fn clear_all_tokens(&self) {
        let list: Vec<Arc<GoogleAccountHandle>> = self
            .handles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        for handle in list {
            *handle.token.lock().await = None;
        }
    }

    /// Drop every handle (e.g. when the OAuth client ID changes and all accounts sign out).
    pub async fn drop_all_handles(&self) {
        let list: Vec<Arc<GoogleAccountHandle>> = {
            let mut map = self.handles.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, h)| h).collect()
        };
        for handle in list {
            *handle.token.lock().await = None;
        }
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use crate::secrets::fake::FakeSecretStore;

    /// Credential provider over an in-memory store.
    pub fn creds() -> Arc<dyn GoogleCredentialProvider> {
        Arc::new(KeychainGoogleCredentials::new(Arc::new(
            FakeSecretStore::default(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::fake::FakeSecretStore;

    #[test]
    fn cached_token_expires_a_minute_early() {
        let now = Instant::now();
        let t = CachedToken::new("t".into(), 3600, now);
        assert!(t.fresh(now + Duration::from_secs(3500)));
        assert!(!t.fresh(now + Duration::from_secs(3541)));
        // A token shorter than the skew is never reused.
        assert!(!CachedToken::new("t".into(), 30, now).fresh(now));
    }

    #[test]
    fn keychain_keys_keep_default_compatible_and_isolate_accounts() {
        assert_eq!(refresh_token_account("default"), "google_refresh_token");
        assert_eq!(
            refresh_token_account("abc123"),
            "google_refresh_token.abc123"
        );
        let store = Arc::new(FakeSecretStore::default());
        let creds = KeychainGoogleCredentials::new(store.clone());
        creds.save_client_secret("s").unwrap();
        creds.save_refresh_token("default", "r-def").unwrap();
        creds.save_refresh_token("acct2", "r-two").unwrap();
        assert_eq!(
            store.get("google_refresh_token").unwrap().as_deref(),
            Some("r-def")
        );
        assert_eq!(
            store.get("google_refresh_token.acct2").unwrap().as_deref(),
            Some("r-two")
        );
        creds.clear_account("default").unwrap();
        assert_eq!(creds.refresh_token("default").unwrap(), None);
        assert_eq!(
            creds.refresh_token("acct2").unwrap().as_deref(),
            Some("r-two")
        );
        assert_eq!(creds.client_secret().unwrap().as_deref(), Some("s"));
    }

    #[test]
    fn generated_account_ids_are_random_lowercase_alphanumeric() {
        let a = new_account_id().unwrap();
        let b = new_account_id().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), 16);
        assert!(valid_account_id(&a));
        assert!(valid_account_id("default"));
        assert!(!valid_account_id(""));
        assert!(!valid_account_id("BadId"));
        assert!(!valid_account_id("a_b"));
        assert!(!valid_account_id("a/b"));
    }

    #[test]
    fn with_authuser_encodes_email_and_preserves_fragment() {
        assert_eq!(
            with_authuser(
                "https://mail.google.com/mail/#inbox/18c0ffee",
                Some("me+work@corp.example")
            ),
            "https://mail.google.com/mail/?authuser=me%2Bwork%40corp.example#inbox/18c0ffee"
        );
        assert_eq!(
            with_authuser(
                "https://www.google.com/calendar/event?eid=abc&authuser=old",
                Some("new@corp.example")
            ),
            "https://www.google.com/calendar/event?eid=abc&authuser=new%40corp.example"
        );
        assert_eq!(
            with_authuser("https://chat.google.com/room/AAA", None),
            "https://chat.google.com/room/AAA"
        );
    }
}
