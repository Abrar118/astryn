//! Agent access: a local MCP server so a coding agent can work with local
//! tasks, Jira tickets, merge requests, the calendar, reports and sync.
//!
//! Shape: the agent launches `astryn --mcp` (the stdio shim in `shim.rs`),
//! which forwards each JSON-RPC line to this server, listening on loopback
//! inside the running app. A connection carries one request, after a mutual
//! challenge-response (`auth.rs`) so the token is never sent over the socket;
//! the reply is one line. The token lives in the OS keychain (`mcp_token`);
//! the shim reads it there, so it is never in the agent's config, in SQLite,
//! or in the webview. The tool allowlist is
//! `tools.rs`; nothing here exposes credentials or provider connections.

mod auth;
mod mail;
mod protocol;
pub mod shim;
pub(crate) mod tools;
mod window;
mod work;

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde::Serialize;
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
const CHAT_KEY: &str = "mcp_chat";
const MAIL_KEY: &str = "mcp_mail";
/// Longest request line accepted.
const MAX_LINE: u64 = 1 << 20;
const MAX_CONNECTIONS: usize = 8;
const READ_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct McpSettings {
    pub enabled: bool,
    pub read_write: bool,
    /// Chat mentions are other people's messages, so they have their own switch.
    pub chat: bool,
    /// Mail is other people's messages, so it has its own switch.
    pub mail: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    pub enabled: bool,
    pub read_write: bool,
    pub chat: bool,
    pub mail: bool,
    pub port: u16,
    pub listening: bool,
    /// What to put in the agent's MCP config (not a secret).
    pub command: String,
    pub args: Vec<String>,
}

pub struct McpState {
    settings: RwLock<McpSettings>,
    /// The current token, for the challenge-response. In memory only.
    token: RwLock<Option<String>>,
    server: tokio::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    listening: Mutex<bool>,
}

impl McpState {
    pub fn new(settings: McpSettings) -> Self {
        Self {
            settings: RwLock::new(settings),
            token: RwLock::new(None),
            server: tokio::sync::Mutex::new(None),
            listening: Mutex::new(false),
        }
    }

    fn settings(&self) -> McpSettings {
        *self.settings.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> McpStatus {
        let s = self.settings();
        McpStatus {
            enabled: s.enabled,
            read_write: s.read_write,
            chat: s.chat,
            mail: s.mail,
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
        chat: flag(db::load_setting(pool, CHAT_KEY).await?),
        mail: flag(db::load_setting(pool, MAIL_KEY).await?),
    })
}

async fn save_settings(pool: &SqlitePool, s: McpSettings) -> Result<(), sqlx::Error> {
    db::save_setting(pool, ENABLED_KEY, &s.enabled.to_string()).await?;
    db::save_setting(pool, READ_WRITE_KEY, &s.read_write.to_string()).await?;
    db::save_setting(pool, CHAT_KEY, &s.chat.to_string()).await?;
    db::save_setting(pool, MAIL_KEY, &s.mail.to_string()).await
}

fn new_token() -> Result<String, CmdError> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|_| CmdError::Internal)?;
    Ok(auth::to_hex(&buf))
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
        *mcp.token.write().unwrap_or_else(|e| e.into_inner()) = None;
        return Ok(());
    }
    let store = app.state::<AppState>().secret_store.clone();
    let token = load_or_create_token(store).await?;
    *mcp.token.write().unwrap_or_else(|e| e.into_inner()) = Some(token);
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

pub async fn set_access(app: &AppHandle, next: McpSettings) -> Result<McpStatus, CmdError> {
    let mcp = app.state::<McpState>();
    let was = mcp.settings();
    save_settings(&app.state::<AppState>().pool, next)
        .await
        .map_err(|_| CmdError::Internal)?;
    *mcp.settings.write().unwrap_or_else(|e| e.into_inner()) = next;
    // The other switches need no restart: they are read on every request.
    if was.enabled != next.enabled {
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
    *mcp.token.write().unwrap_or_else(|e| e.into_inner()) = Some(token);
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

/// One request per connection, after both sides prove they know the token. A
/// failed proof closes the connection without a word.
async fn handle_connection(app: &AppHandle, stream: TcpStream) {
    let Some(token) = app
        .state::<McpState>()
        .token
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    else {
        return;
    };
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let Some(request) = authenticated_request(&mut reader, &mut writer, &token).await else {
        return;
    };
    if let Some(reply) = protocol::handle(app, request.trim()).await {
        let _ = writer.write_all(reply.as_bytes()).await;
        let _ = writer.write_all(b"\n").await;
    }
}

/// The server half of the handshake, then the request line.
async fn authenticated_request<R, W>(reader: &mut R, writer: &mut W, token: &str) -> Option<String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWriteExt + Unpin,
{
    let ns = auth::nonce()?;
    writer.write_all(format!("{ns}\n").as_bytes()).await.ok()?;
    let hello = timeout(READ_TIMEOUT, read_line(reader, 256)).await.ok()??;
    let (nc, given) = hello.trim().split_once(' ')?;
    if nc.len() > 64 || !auth::verify(token, auth::CLIENT, &ns, nc, given) {
        return None;
    }
    let ours = auth::proof(token, auth::SERVER, &ns, nc);
    writer
        .write_all(format!("{ours}\n").as_bytes())
        .await
        .ok()?;
    timeout(READ_TIMEOUT, read_line(reader, MAX_LINE))
        .await
        .ok()?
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

    /// The real shim exchange against the real server handshake over TCP.
    async fn serve_one(token: &'static str) -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (r, mut w) = stream.into_split();
                let mut r = BufReader::new(r);
                if let Some(req) = authenticated_request(&mut r, &mut w, token).await {
                    let _ = w
                        .write_all(format!("echo:{}\n", req.trim()).as_bytes())
                        .await;
                }
            }
        });
        port
    }

    #[tokio::test]
    async fn the_shim_and_the_server_agree_on_the_handshake() {
        let port = serve_one("tok").await;
        let line = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let ok = tokio::task::spawn_blocking(move || shim::forward_for_test("tok", port, line))
            .await
            .unwrap();
        assert_eq!(ok.as_deref(), Some(format!("echo:{line}").as_str()));
        let bad = tokio::task::spawn_blocking(move || shim::forward_for_test("wrong", port, line))
            .await
            .unwrap();
        assert!(bad.unwrap().contains("authenticate"));
    }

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

    #[tokio::test]
    async fn everything_starts_off_and_each_switch_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        assert_eq!(load_settings(&pool).await.unwrap(), McpSettings::default());
        let chat_only = McpSettings {
            enabled: true,
            read_write: false,
            chat: true,
            mail: false,
        };
        save_settings(&pool, chat_only).await.unwrap();
        assert_eq!(load_settings(&pool).await.unwrap(), chat_only);
        let mail_only = McpSettings {
            enabled: true,
            read_write: false,
            chat: false,
            mail: true,
        };
        save_settings(&pool, mail_only).await.unwrap();
        assert_eq!(load_settings(&pool).await.unwrap(), mail_only);
    }

    #[test]
    fn tokens_are_long_random_hex() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
