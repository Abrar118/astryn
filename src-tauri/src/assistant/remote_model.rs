//! The desktop's model, used from another computer. This file holds both ends'
//! wire types and the client that calls the desktop's two model routes over
//! Tailscale. The desktop only runs the model: every tool runs on this computer.

use std::sync::atomic::Ordering;
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, COOKIE, HOST, ORIGIN, SET_COOKIE};
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::Instant;

use super::chat::{self, ChatClient};
use super::engine;
use super::router::{ChatEvent, ModelState, Reply, RouterError, ToolCall};
use crate::commands::AppState;
use crate::db;
use crate::phone::guard::{valid_host, SESSION_COOKIE_NAME};

/// Keychain account holding the pairing session with the desktop.
pub const SESSION_ACCOUNT: &str = "remote_model_session";
const PLACE_KEY: &str = "assistant_model_place";
const HOST_KEY: &str = "assistant_remote_host";
const REMOTE: &str = "remote";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
const CANCEL_CHECK_INTERVAL: Duration = Duration::from_millis(200);
/// The desktop sends a blank line every few seconds while it works.
const SILENCE_LIMIT: Duration = Duration::from_secs(60);
const MAX_LINE_BYTES: usize = 1024 * 1024;
const MAX_TEXT_BYTES: usize = 256 * 1024;
/// A chat request with its tools; also what the desktop accepts.
pub const MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024;

pub const BAD_CODE_MSG: &str = "Wrong or expired code.";
pub const BAD_HOST_MSG: &str = "Enter the desktop's Tailscale name, such as pc.tail1234.ts.net.";

/// What `POST /api/model/chat` takes.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelRequest {
    pub messages: Vec<Value>,
    #[serde(default)]
    pub tools: Vec<Value>,
    /// Ask for a tool call before the first words of the answer.
    #[serde(default)]
    pub require_tool: bool,
}

impl ModelRequest {
    pub fn is_valid(&self) -> bool {
        !self.messages.is_empty()
            && self.messages.iter().all(|m| {
                matches!(
                    m.get("role").and_then(Value::as_str),
                    Some("system" | "user" | "assistant" | "tool")
                )
            })
            && self.tools.iter().all(Value::is_object)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// Why the desktop gave no answer. No model names or server details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelError {
    Busy,
    Off,
    Failed,
}

/// One line of the streamed answer.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ModelLine {
    Text {
        delta: String,
    },
    Thinking {
        delta: String,
    },
    #[serde(rename_all = "camelCase")]
    Done {
        text: String,
        tool_calls: Vec<WireCall>,
        used: Option<u64>,
    },
    Error {
        error: ModelError,
    },
}

/// What `GET /api/model` answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelView {
    pub model: Option<String>,
    pub loaded: bool,
    pub context: Option<u64>,
    /// Another answer or model holds it right now.
    pub busy: bool,
    /// False when the assistant is off or not set up on the desktop.
    pub on: bool,
}

pub struct RemoteModel {
    http: Client,
    base: Url,
    host: String,
    token: String,
}

fn http_client() -> Result<Client, RouterError> {
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .map_err(|_| RouterError::DesktopOffline)
}

/// `https://desktop.ts.net`, or `None` for anything else.
fn base_url(host: &str) -> Option<Url> {
    if !valid_host(host) {
        return None;
    }
    Url::parse(&format!("https://{host}/")).ok()
}

/// Lowercases and drops a pasted `https://` and trailing slash.
pub fn clean_host(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    let bare = lower.strip_prefix("https://").unwrap_or(&lower);
    bare.trim_end_matches('/').to_string()
}

fn status_error(status: StatusCode) -> RouterError {
    match status {
        StatusCode::UNAUTHORIZED => RouterError::PairAgain,
        StatusCode::CONFLICT => RouterError::DesktopBusy,
        s if s.is_success() => RouterError::Bad,
        // Tailscale answers 502 when the desktop app is closed.
        s if s.is_server_error() => RouterError::DesktopOffline,
        _ => RouterError::Bad,
    }
}

fn session_token(resp: &reqwest::Response) -> Option<String> {
    resp.headers().get_all(SET_COOKIE).iter().find_map(|value| {
        let first = value.to_str().ok()?.split(';').next()?;
        let (name, token) = first.split_once('=')?;
        (name.trim() == SESSION_COOKIE_NAME && !token.is_empty()).then(|| token.to_string())
    })
}

/// Trades the desktop's 8-digit code for a session token.
async fn pair_at(base: Url, host: &str, code: &str, name: &str) -> Result<String, String> {
    let offline = || RouterError::DesktopOffline.to_string();
    let url = base.join("api/pair").map_err(|_| offline())?;
    let resp = http_client()
        .map_err(|e| e.to_string())?
        .post(url)
        .timeout(CALL_TIMEOUT)
        .header(HOST, host)
        .header(ORIGIN, format!("https://{host}"))
        .json(&json!({ "code": code.trim(), "name": name }))
        .send()
        .await
        .map_err(|_| offline())?;
    if resp.status() == StatusCode::FORBIDDEN {
        return Err(BAD_CODE_MSG.to_string());
    }
    if !resp.status().is_success() {
        return Err(status_error(resp.status()).to_string());
    }
    session_token(&resp).ok_or_else(|| RouterError::Bad.to_string())
}

pub async fn pair(host: &str, code: &str, name: &str) -> Result<String, String> {
    let base = base_url(host).ok_or_else(|| BAD_HOST_MSG.to_string())?;
    pair_at(base, host, code, name).await
}

impl RemoteModel {
    pub fn new(host: &str, token: String) -> Result<Self, RouterError> {
        let base = base_url(host).ok_or(RouterError::DesktopOffline)?;
        Self::with_base(base, host, token)
    }

    fn with_base(base: Url, host: &str, token: String) -> Result<Self, RouterError> {
        Ok(Self {
            http: http_client()?,
            base,
            host: host.to_string(),
            token,
        })
    }

    /// For tests against a server on this computer.
    #[cfg(test)]
    pub(crate) fn at(base: Url, host: &str, token: String) -> Self {
        Self::with_base(base, host, token).expect("client")
    }

    #[cfg(test)]
    pub(crate) async fn pair_for_test(base: Url, host: &str, code: &str) -> Result<String, String> {
        pair_at(base, host, code, "test").await
    }

    fn cookie(&self) -> String {
        format!("{SESSION_COOKIE_NAME}={}", self.token)
    }

    fn url(&self, path: &str) -> Result<Url, RouterError> {
        self.base.join(path).map_err(|_| RouterError::Bad)
    }

    pub async fn info(&self) -> Result<ModelView, RouterError> {
        let resp = self
            .http
            .get(self.url("api/model")?)
            .timeout(CALL_TIMEOUT)
            .header(HOST, &self.host)
            .header(COOKIE, self.cookie())
            .send()
            .await
            .map_err(|_| RouterError::DesktopOffline)?;
        if !resp.status().is_success() {
            return Err(status_error(resp.status()));
        }
        resp.json().await.map_err(|_| RouterError::Bad)
    }

    /// Runs the model once on the desktop and passes on the words as they come.
    pub async fn complete(
        &self,
        request: &ModelRequest,
        limit: Duration,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
        on_event: &mut (dyn FnMut(ChatEvent) + Send),
    ) -> Result<Reply, RouterError> {
        let body = serde_json::to_vec(request).map_err(|_| RouterError::Bad)?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err(RouterError::TooLarge);
        }
        let req = self
            .http
            .post(self.url("api/model/chat")?)
            .header(HOST, &self.host)
            .header(ORIGIN, format!("https://{}", self.host))
            .header(CONTENT_TYPE, "application/json")
            .header(COOKIE, self.cookie())
            .body(body);
        let deadline = Instant::now() + limit;
        let mut resp = {
            let mut send = std::pin::pin!(req.send());
            loop {
                if !keep_going() {
                    return Err(RouterError::Canceled);
                }
                if Instant::now() >= deadline {
                    return Err(RouterError::Timeout);
                }
                if let Ok(res) = tokio::time::timeout(CANCEL_CHECK_INTERVAL, send.as_mut()).await {
                    break res.map_err(|_| RouterError::DesktopOffline)?;
                }
            }
        };
        if !resp.status().is_success() {
            return Err(status_error(resp.status()));
        }

        let mut buf: Vec<u8> = Vec::new();
        let mut text_bytes = 0;
        loop {
            let chunk = {
                let mut next = std::pin::pin!(resp.chunk());
                let quiet_until = Instant::now() + SILENCE_LIMIT;
                loop {
                    // Returning drops the response, which stops the desktop's model.
                    if !keep_going() {
                        return Err(RouterError::Canceled);
                    }
                    if Instant::now() >= deadline {
                        return Err(RouterError::Timeout);
                    }
                    if Instant::now() >= quiet_until {
                        return Err(RouterError::DesktopOffline);
                    }
                    if let Ok(res) =
                        tokio::time::timeout(CANCEL_CHECK_INTERVAL, next.as_mut()).await
                    {
                        break res.map_err(|_| RouterError::DesktopOffline)?;
                    }
                }
            };
            // The stream ended without saying it was done.
            let Some(bytes) = chunk else {
                return Err(RouterError::DesktopOffline);
            };
            buf.extend_from_slice(&bytes);
            while let Some(end) = buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = buf.drain(..=end).collect();
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                match serde_json::from_slice(&line).map_err(|_| RouterError::Bad)? {
                    ModelLine::Text { delta } => {
                        text_bytes += delta.len();
                        if text_bytes > MAX_TEXT_BYTES {
                            return Err(RouterError::Bad);
                        }
                        on_event(ChatEvent::Text { delta });
                    }
                    ModelLine::Thinking { delta } => on_event(ChatEvent::Thinking { delta }),
                    ModelLine::Done {
                        text,
                        tool_calls,
                        used,
                    } => {
                        return Ok(Reply {
                            text,
                            used,
                            tool_calls: tool_calls
                                .into_iter()
                                .map(|c| ToolCall {
                                    id: c.id,
                                    name: c.name,
                                    arguments: c.arguments,
                                })
                                .collect(),
                        })
                    }
                    ModelLine::Error { error } => {
                        return Err(match error {
                            ModelError::Busy => RouterError::DesktopBusy,
                            ModelError::Off => RouterError::DesktopOff,
                            ModelError::Failed => RouterError::DesktopFailed,
                        })
                    }
                }
            }
            if buf.len() > MAX_LINE_BYTES {
                return Err(RouterError::Bad);
            }
        }
    }
}

/// The chat loop's view of the desktop's model for one answer.
pub(crate) struct RemoteClient<'a> {
    pub model: &'a RemoteModel,
    pub tools: &'a [Value],
    pub require_lookup: bool,
    pub limit: Duration,
}

impl ChatClient for RemoteClient<'_> {
    async fn chat(
        &self,
        messages: &[Value],
        with_tools: bool,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
        on_event: &mut (dyn FnMut(ChatEvent) + Send),
    ) -> Result<Reply, RouterError> {
        let request = ModelRequest {
            messages: messages.to_vec(),
            tools: if with_tools {
                self.tools.to_vec()
            } else {
                Vec::new()
            },
            require_tool: with_tools && self.require_lookup,
        };
        self.model
            .complete(&request, self.limit, keep_going, on_event)
            .await
    }
}

/// True when the owner picked "Another computer" for the model.
pub async fn is_on(pool: &sqlx::SqlitePool) -> Result<bool, String> {
    Ok(db::load_setting(pool, PLACE_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .as_deref()
        == Some(REMOTE))
}

pub async fn set_on(pool: &sqlx::SqlitePool, on: bool) -> Result<(), String> {
    db::save_setting(pool, PLACE_KEY, if on { REMOTE } else { "local" })
        .await
        .map_err(|_| "Internal error.".to_string())
}

pub async fn load_host(pool: &sqlx::SqlitePool) -> Result<Option<String>, String> {
    Ok(db::load_setting(pool, HOST_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .filter(|h| !h.is_empty()))
}

pub async fn load_token(state: &AppState) -> Result<Option<String>, String> {
    let store = state.secret_store.clone();
    tokio::task::spawn_blocking(move || store.get(SESSION_ACCOUNT))
        .await
        .map_err(|_| "Internal error.".to_string())?
        .map_err(|_| "Could not access secure storage.".to_string())
}

/// Stores a finished pairing and switches to the desktop's model.
pub async fn save_pairing(state: &AppState, host: &str, token: String) -> Result<(), String> {
    let store = state.secret_store.clone();
    tokio::task::spawn_blocking(move || store.set(SESSION_ACCOUNT, &token))
        .await
        .map_err(|_| "Internal error.".to_string())?
        .map_err(|_| "Could not access secure storage.".to_string())?;
    db::save_setting(&state.pool, HOST_KEY, host)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    set_on(&state.pool, true).await
}

pub async fn forget(state: &AppState) -> Result<(), String> {
    let store = state.secret_store.clone();
    tokio::task::spawn_blocking(move || store.delete(SESSION_ACCOUNT))
        .await
        .map_err(|_| "Internal error.".to_string())?
        .map_err(|_| "Could not access secure storage.".to_string())?;
    db::save_setting(&state.pool, HOST_KEY, "")
        .await
        .map_err(|_| "Internal error.".to_string())?;
    set_on(&state.pool, false).await
}

/// The paired desktop, when the owner chose it. `Err(PairAgain)` when chosen
/// but no longer paired.
pub async fn chosen(state: &AppState) -> Result<Option<RemoteModel>, String> {
    if !is_on(&state.pool).await? {
        return Ok(None);
    }
    let host = load_host(&state.pool).await?;
    let token = load_token(state).await?;
    let (Some(host), Some(token)) = (host, token) else {
        return Err(RouterError::PairAgain.to_string());
    };
    RemoteModel::new(&host, token)
        .map(Some)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tailscale_names_become_a_desktop_address() {
        assert_eq!(clean_host(" https://PC.tail1.ts.net/ "), "pc.tail1.ts.net");
        assert!(base_url("pc.tail1.ts.net").is_some());
        for bad in ["localhost", "192.168.1.2", "evil.com", "pc.ts.net:443", ""] {
            assert!(base_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn request_needs_known_roles() {
        let ok = ModelRequest {
            messages: vec![json!({ "role": "user", "content": "hi" })],
            tools: Vec::new(),
            require_tool: false,
        };
        assert!(ok.is_valid());
        let empty = ModelRequest {
            messages: Vec::new(),
            ..ok
        };
        assert!(!empty.is_valid());
        let odd = ModelRequest {
            messages: vec![json!({ "role": "developer" })],
            tools: Vec::new(),
            require_tool: false,
        };
        assert!(!odd.is_valid());
    }

    #[tokio::test]
    async fn a_desktop_that_does_not_answer_is_offline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let model = RemoteModel::at(
            Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(),
            "pc.tail1.ts.net",
            "token".into(),
        );
        assert_eq!(model.info().await, Err(RouterError::DesktopOffline));
    }
}

// ── The desktop's side ──────────────────────────────────────────────────────

/// What the desktop tells a paired computer about its model.
pub(crate) async fn desktop_view(state: &AppState) -> ModelView {
    let Ok((router, model)) = engine::connect(state).await else {
        return ModelView {
            model: None,
            loaded: false,
            context: None,
            busy: false,
            on: false,
        };
    };
    let working = state.assistant.busy.try_lock().is_err();
    let list = router.models().await.unwrap_or_default();
    let in_memory = |state: ModelState| {
        matches!(
            state,
            ModelState::Loading | ModelState::Loaded | ModelState::Sleeping
        )
    };
    let ours = list.iter().find(|m| m.id == model);
    let other = list.iter().any(|m| m.id != model && in_memory(m.state));
    ModelView {
        loaded: ours.is_some_and(|m| in_memory(m.state)),
        context: ours.and_then(|m| m.context_length),
        busy: working || other,
        on: true,
        model: Some(model),
    }
}

/// Runs the model for a paired computer, waiting its turn with the desktop's
/// own chats. It only returns words and the tool calls asked for; it never runs
/// a tool. `keep_going` turns false when the other computer goes away.
pub(crate) async fn desktop_chat(
    state: &AppState,
    request: ModelRequest,
    keep_going: &(dyn Fn() -> bool + Send + Sync),
    lines: UnboundedSender<ModelLine>,
) {
    let generation = state.assistant.generation.load(Ordering::SeqCst);
    let keep =
        move || keep_going() && state.assistant.generation.load(Ordering::SeqCst) == generation;
    let keep_ref: &(dyn Fn() -> bool + Send + Sync) = &keep;
    let _chatting = state.assistant.chatting();
    let words = lines.clone();
    let outcome = engine::with_model(state, false, keep_ref, |router, model| async move {
        let body = chat::request_body(&request.messages, &request.tools, request.require_tool);
        let mut on_event = |event: ChatEvent| {
            let _ = match event {
                ChatEvent::Text { delta } => words.send(ModelLine::Text { delta }),
                ChatEvent::Thinking { delta } => words.send(ModelLine::Thinking { delta }),
                _ => Ok(()),
            };
        };
        router
            .chat(&model, body, chat::CALL_LIMIT, keep_ref, &mut on_event)
            .await
            .map_err(|e| e.to_string())
    })
    .await;
    let last = match outcome {
        Ok(reply) => ModelLine::Done {
            text: reply.text,
            used: reply.used,
            tool_calls: reply
                .tool_calls
                .into_iter()
                .map(|c| WireCall {
                    id: c.id,
                    name: c.name,
                    arguments: c.arguments,
                })
                .collect(),
        },
        Err(err) => ModelLine::Error {
            error: if err.starts_with("Another model is loaded:") {
                ModelError::Busy
            } else if err == engine::OFF_MSG {
                ModelError::Off
            } else {
                ModelError::Failed
            },
        },
    };
    let _ = lines.send(last);
}
