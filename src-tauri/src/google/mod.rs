//! Shared Google account foundation. One OAuth sign-in (the user's OWN Cloud
//! OAuth client, installed-app loopback flow with PKCE) serves every Google
//! module; each module declares the scopes it needs in `scopes::MODULE_SCOPES`.
//!
//! - `oauth`: PKCE, state, loopback callback, token parsing (pure + loopback).
//! - `client`: token endpoint calls and the shared authorized JSON client
//!   (401 -> refresh once -> retry, 429/5xx backoff, pagination helper).
//! - `scopes`: module -> scopes table and the "needs reconnect" rule.
//! - `calendar`: Google Calendar parsing and sync planning.
//! - `tasks`: Google Tasks parsing, request bodies and URL building.
//! - `chat`, `gmail`: Google Chat and Gmail parsing and URL building (read-only).
//!
//! The client secret and refresh token live only in the OS keychain
//! (`google_client_secret`, `google_refresh_token`); the access token lives in
//! memory with its expiry and is never persisted or returned to TypeScript.

pub mod calendar;
pub mod chat;
pub mod client;
pub mod drive;
pub mod gmail;
pub mod oauth;
pub mod scopes;
pub mod tasks;

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sqlx::SqlitePool;
use tokio::sync::{Mutex, Notify};

use crate::secrets::{SecretError, SecretStore};

pub const CLIENT_SECRET_ACCOUNT: &str = "google_client_secret";
pub const REFRESH_TOKEN_ACCOUNT: &str = "google_refresh_token";
pub const CLIENT_ID_KEY: &str = "google_client_id";
pub const EMAIL_KEY: &str = "google_email";
pub const SCOPES_KEY: &str = "google_scopes";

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
    fn refresh_token(&self) -> Result<Option<String>, SecretError>;
    fn save_refresh_token(&self, token: &str) -> Result<(), SecretError>;
    /// Forget the signed-in account (refresh token) but keep the client secret.
    fn clear_account(&self) -> Result<(), SecretError>;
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
    fn refresh_token(&self) -> Result<Option<String>, SecretError> {
        self.store.get(REFRESH_TOKEN_ACCOUNT)
    }
    fn save_refresh_token(&self, token: &str) -> Result<(), SecretError> {
        self.store.set(REFRESH_TOKEN_ACCOUNT, token)
    }
    fn clear_account(&self) -> Result<(), SecretError> {
        self.store.delete(REFRESH_TOKEN_ACCOUNT)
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

/// Everything the Google commands share, held as one `AppState` field.
pub struct GoogleState {
    pub creds: Arc<dyn GoogleCredentialProvider>,
    pub api: client::GoogleApi,
    pub pool: SqlitePool,
    /// The cached access token. Held across a refresh, so concurrent callers
    /// share one refresh (single-flight).
    pub token: Mutex<Option<CachedToken>>,
    /// Serializes account mutations (client config, completing sign-in, sign-out).
    pub lock: Mutex<()>,
    /// Bumped by sign-in, sign-out and client changes: the account changed.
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
    /// Bumped by every Google Tasks cache wipe or module disable; guards late writes.
    pub tasks_generation: AtomicU64,
    /// Serializes Google Drive source checks and syncs.
    pub drive_lock: Mutex<()>,
    /// Bumped by every Drive cache wipe or module disable; guards late writes.
    pub drive_generation: AtomicU64,
    /// Serializes Google Chat syncs.
    pub chat_lock: Mutex<()>,
    /// Bumped by every Chat cache wipe or module disable; guards late writes.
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
            token: Mutex::new(None),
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
    fn clearing_the_account_keeps_the_client_secret() {
        let creds = KeychainGoogleCredentials::new(Arc::new(FakeSecretStore::default()));
        creds.save_client_secret("s").unwrap();
        creds.save_refresh_token("r").unwrap();
        creds.clear_account().unwrap();
        assert_eq!(creds.refresh_token().unwrap(), None);
        assert_eq!(creds.client_secret().unwrap().as_deref(), Some("s"));
    }
}
