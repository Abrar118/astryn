//! Agent access: a local MCP server so a coding agent can work with local
//! tasks, the calendar, reports and sync.
//!
//! Shape: the agent launches `astryn --mcp` (the stdio shim in `shim.rs`),
//! which forwards each JSON-RPC line to this server, listening on loopback
//! inside the running app. A connection carries one request: the access token,
//! a newline, the request line; the reply is one line. The token lives in the
//! OS keychain (`mcp_token`); the shim reads it there, so it is never in the
//! agent's config, in SQLite, or in the webview. The tool allowlist is
//! `tools.rs`; nothing here exposes credentials or provider connections.

mod protocol;
pub mod shim;
mod tools;
mod window;

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncBufRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

use crate::commands::{AppState, CmdError};
use crate::db;
use crate::secrets::SecretStore;

pub const DEFAULT_PORT: u16 = 47821;
pub const TOKEN_ACCOUNT: &str = "mcp_token";
const ENABLED_KEY: &str = "mcp_enabled";
const READ_WRITE_KEY: &str = "mcp_read_write";
/// Longest request line accepted.
const MAX_LINE: u64 = 1 << 20;
const MAX_CONNECTIONS: usize = 8;
const READ_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct McpSettings {
    pub enabled: bool,
    pub read_write: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    pub enabled: bool,
    pub read_write: bool,
    pub port: u16,
    pub listening: bool,
    /// What to put in the agent's MCP config (not a secret).
    pub command: String,
    pub args: Vec<String>,
}

pub struct McpState {
    settings: RwLock<McpSettings>,
    /// SHA-256 of the current token; requests carry the token itself.
    token_hash: RwLock<Option<[u8; 32]>>,
    server: tokio::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    listening: Mutex<bool>,
}

impl McpState {
    pub fn new(settings: McpSettings) -> Self {
        Self {
            settings: RwLock::new(settings),
            token_hash: RwLock::new(None),
            server: tokio::sync::Mutex::new(None),
            listening: Mutex::new(false),
        }
    }

    pub fn read_write(&self) -> bool {
        self.settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .read_write
    }

    fn settings(&self) -> McpSettings {
        *self.settings.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> McpStatus {
        let s = self.settings();
        McpStatus {
            enabled: s.enabled,
            read_write: s.read_write,
            port: DEFAULT_PORT,
            listening: *self.listening.lock().unwrap_or_else(|e| e.into_inner()),
            command: std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "astryn".to_string()),
            args: vec!["--mcp".to_string()],
        }
    }
}

pub async fn load_settings(pool: &SqlitePool) -> Result<McpSettings, sqlx::Error> {
    let flag = |v: Option<String>| v.as_deref() == Some("true");
    Ok(McpSettings {
        enabled: flag(db::load_setting(pool, ENABLED_KEY).await?),
        read_write: flag(db::load_setting(pool, READ_WRITE_KEY).await?),
    })
}

async fn save_settings(pool: &SqlitePool, s: McpSettings) -> Result<(), sqlx::Error> {
    db::save_setting(pool, ENABLED_KEY, &s.enabled.to_string()).await?;
    db::save_setting(pool, READ_WRITE_KEY, &s.read_write.to_string()).await
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn new_token() -> Result<String, CmdError> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|_| CmdError::Internal)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// The keychain token, created on first use. Keychain calls run off the executor.
async fn load_or_create_token(store: Arc<dyn SecretStore>) -> Result<String, CmdError> {
    tokio::task::spawn_blocking(move || {
        if let Some(t) = store
            .get(TOKEN_ACCOUNT)
            .map_err(|_| CmdError::SecretStore)?
        {
            return Ok(t);
        }
        let t = new_token()?;
        store
            .set(TOKEN_ACCOUNT, &t)
            .map_err(|_| CmdError::SecretStore)?;
        Ok(t)
    })
    .await
    .map_err(|_| CmdError::Internal)?
}

/// (Re)start or stop the listener to match the saved settings.
async fn reconcile(app: &AppHandle) -> Result<(), CmdError> {
    let mcp = app.state::<McpState>();
    let mut server = mcp.server.lock().await;
    if let Some(handle) = server.take() {
        handle.abort();
        let _ = handle.await; // the listener is dropped once the task ends
    }
    *mcp.listening.lock().unwrap_or_else(|e| e.into_inner()) = false;
    if !mcp.settings().enabled {
        return Ok(());
    }
    let store = app.state::<AppState>().secret_store.clone();
    let token = load_or_create_token(store).await?;
    *mcp.token_hash.write().unwrap_or_else(|e| e.into_inner()) = Some(hash(&token));
    // Loopback only: never reachable from another machine.
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, DEFAULT_PORT))
        .await
        .map_err(|_| CmdError::AgentPortInUse)?;
    *mcp.listening.lock().unwrap_or_else(|e| e.into_inner()) = true;
    *server = Some(tauri::async_runtime::spawn(accept_loop(
        app.clone(),
        listener,
    )));
    Ok(())
}

/// Start at launch when the owner left agent access on.
pub async fn start_on_launch(app: &AppHandle) {
    let _ = reconcile(app).await;
}

pub async fn set_access(
    app: &AppHandle,
    enabled: bool,
    read_write: bool,
) -> Result<McpStatus, CmdError> {
    let mcp = app.state::<McpState>();
    let next = McpSettings {
        enabled,
        read_write,
    };
    let was = mcp.settings();
    save_settings(&app.state::<AppState>().pool, next)
        .await
        .map_err(|_| CmdError::Internal)?;
    *mcp.settings.write().unwrap_or_else(|e| e.into_inner()) = next;
    // Switching read/write needs no restart: the mode is read on every request.
    if was.enabled != enabled {
        reconcile(app).await?;
    }
    Ok(mcp.status())
}

/// Replace the token: the old one stops working at once. Shims re-read the
/// keychain on their next request, so connected agents keep working.
pub async fn regenerate_token(app: &AppHandle) -> Result<McpStatus, CmdError> {
    let store = app.state::<AppState>().secret_store.clone();
    let token = new_token()?;
    let t = token.clone();
    tokio::task::spawn_blocking(move || store.set(TOKEN_ACCOUNT, &t))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?;
    let mcp = app.state::<McpState>();
    *mcp.token_hash.write().unwrap_or_else(|e| e.into_inner()) = Some(hash(&token));
    Ok(mcp.status())
}

async fn accept_loop(app: AppHandle, listener: TcpListener) {
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue; // too many at once: drop the connection
        };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            handle_connection(&app, stream).await;
            drop(permit);
        });
    }
}

/// One request per connection. A wrong or missing token closes it silently.
async fn handle_connection(app: &AppHandle, stream: TcpStream) {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let Some(given) = timeout(READ_TIMEOUT, read_line(&mut reader, 256))
        .await
        .ok()
        .flatten()
    else {
        return;
    };
    let expected = *app
        .state::<McpState>()
        .token_hash
        .read()
        .unwrap_or_else(|e| e.into_inner());
    if expected != Some(hash(given.trim())) {
        return;
    }
    let Some(request) = timeout(READ_TIMEOUT, read_line(&mut reader, MAX_LINE))
        .await
        .ok()
        .flatten()
    else {
        return;
    };
    if let Some(reply) = protocol::handle(app, request.trim()).await {
        let _ = writer.write_all(reply.as_bytes()).await;
        let _ = writer.write_all(b"\n").await;
    }
}

/// One `\n`-terminated line of at most `max` bytes, else `None`.
async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R, max: u64) -> Option<String> {
    let mut buf = Vec::new();
    let mut limited = reader.take(max);
    tokio::io::AsyncBufReadExt::read_until(&mut limited, b'\n', &mut buf)
        .await
        .ok()?;
    if buf.last() != Some(&b'\n') {
        return None;
    }
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_line_returns_one_line() {
        let mut r = BufReader::new(&b"abc\nrest"[..]);
        assert_eq!(read_line(&mut r, 16).await.as_deref(), Some("abc\n"));
        assert_eq!(read_line(&mut r, 16).await, None); // "rest" never ends
    }

    #[tokio::test]
    async fn read_line_refuses_an_overlong_line() {
        let long = vec![b'a'; 300];
        let mut data = long.clone();
        data.push(b'\n');
        let mut r = BufReader::new(&data[..]);
        assert_eq!(read_line(&mut r, 256).await, None);
    }

    #[test]
    fn tokens_are_long_random_hex() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
