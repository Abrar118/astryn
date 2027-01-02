//! Client for the local llama.cpp router server.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use reqwest::header::AUTHORIZATION;
use reqwest::redirect::Policy;
use reqwest::{Client, Method, StatusCode, Url};
use serde::Serialize;
use serde_json::Value;
use tokio::time::Instant;

use super::trace;
use crate::generators::llm::ThinkFilter;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
const CANCEL_CHECK_INTERVAL: Duration = Duration::from_millis(200);
const MAX_TOOL_CALLS: usize = 16;
const MAX_ARGS_BYTES: usize = 64 * 1024;
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Thinking past this is no longer passed on; the answer still arrives.
const MAX_THINKING_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RouterError {
    #[error("The model server isn't running.")]
    Down,
    #[error("The model server rejected the key.")]
    Unauthorized,
    #[error("Another model is loaded: {0}")]
    OtherModelLoaded(String),
    #[error("That model isn't on the server.")]
    ModelMissing,
    #[error("The model couldn't be loaded.")]
    LoadFailed,
    #[error("The model took too long.")]
    Timeout,
    #[error("Stopped.")]
    Canceled,
    #[error("The assistant only uses a model on this computer.")]
    NotLocal,
    #[error("The model server sent an unexpected answer.")]
    Bad,
    #[error("The desktop is offline.")]
    DesktopOffline,
    #[error("The desktop is busy.")]
    DesktopBusy,
    #[error("Pair with the desktop again.")]
    PairAgain,
    #[error("The assistant is off on the desktop.")]
    DesktopOff,
    #[error("The desktop couldn't answer.")]
    DesktopFailed,
    #[error("This chat is too long to send to the desktop.")]
    TooLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    Unloaded,
    Loading,
    Loaded,
    Sleeping,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    pub state: ModelState,
    /// The context window of one request, when the server says.
    pub context_length: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reply {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    /// Tokens in the context after this call, when the server says.
    pub used: Option<u64>,
}

/// What the assistant is doing while it answers. The router only sends `Text`
/// and `Thinking`; the chat loop adds the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ChatEvent {
    Text {
        delta: String,
    },
    Thinking {
        delta: String,
    },
    Tool {
        id: String,
        name: String,
        args: String,
    },
    ToolResult {
        id: String,
        ok: bool,
        result: String,
    },
    Context {
        used: u64,
        max: Option<u64>,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct LoadTiming {
    pub poll: Duration,
    pub limit: Duration,
}

impl Default for LoadTiming {
    fn default() -> Self {
        Self {
            poll: Duration::from_secs(1),
            limit: Duration::from_secs(5 * 60),
        }
    }
}

#[derive(Clone)]
pub struct Router {
    http: Client,
    base: Url,
    key: Option<String>,
}

impl Router {
    pub fn new(base: &str, key: Option<String>) -> Result<Self, RouterError> {
        let mut url = Url::parse(base.trim()).map_err(|_| RouterError::NotLocal)?;
        if url.scheme() != "http" {
            return Err(RouterError::NotLocal);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(RouterError::NotLocal);
        }
        if !matches!(url.path(), "" | "/" | "/v1" | "/v1/") {
            return Err(RouterError::NotLocal);
        }
        let host = url.host_str().ok_or(RouterError::NotLocal)?;
        let is_localhost = host == "localhost";
        let is_loopback = if is_localhost {
            true
        } else if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            inner.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback())
        } else {
            host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
        };
        if !is_loopback {
            return Err(RouterError::NotLocal);
        }
        if is_localhost {
            url.set_host(Some("127.0.0.1"))
                .map_err(|_| RouterError::NotLocal)?;
        }
        url.set_path("");
        url.set_query(None);
        url.set_fragment(None);

        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|_| RouterError::Down)?;
        Ok(Self {
            http,
            base: url,
            key: key.filter(|k| !k.is_empty()),
        })
    }

    /// Returns true when `GET /health` succeeds (requires no API key).
    pub async fn health(&self) -> bool {
        let Ok(url) = self.base.join("/health") else {
            return false;
        };
        self.http
            .get(url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .ok()
            .is_some_and(|r| r.status().is_success())
    }

    pub async fn models(&self) -> Result<Vec<ModelInfo>, RouterError> {
        let resp = self
            .request(Method::GET, "/models")?
            .timeout(CALL_TIMEOUT)
            .send()
            .await
            .map_err(|_| RouterError::Down)?;
        check_status(resp.status())?;
        let v: Value = resp.json().await.map_err(|e| {
            if e.is_timeout() {
                RouterError::Down
            } else {
                RouterError::Bad
            }
        })?;
        parse_models(&v)
    }

    pub async fn unload(&self, id: &str) -> Result<(), RouterError> {
        let resp = self
            .request(Method::POST, "/models/unload")?
            .timeout(CALL_TIMEOUT)
            .json(&serde_json::json!({ "model": id }))
            .send()
            .await
            .map_err(|_| RouterError::Down)?;
        check_status(resp.status())
    }

    /// Ok(true) when this call loaded the model, Ok(false) when it was already loaded.
    pub async fn ensure_loaded(
        &self,
        id: &str,
        replace: bool,
        timing: LoadTiming,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<bool, RouterError> {
        let deadline = Instant::now() + timing.limit;
        if !keep_going() {
            return Err(RouterError::Canceled);
        }
        let list = self.models().await?;
        let mut ours = list
            .iter()
            .find(|m| m.id == id)
            .ok_or(RouterError::ModelMissing)?
            .state;
        if matches!(ours, ModelState::Loaded | ModelState::Sleeping) {
            return Ok(false);
        }

        let others: Vec<String> = list
            .iter()
            .filter(|m| m.id != id && is_active(m.state))
            .map(|m| m.id.clone())
            .collect();
        if !others.is_empty() {
            if !replace {
                return Err(RouterError::OtherModelLoaded(others[0].clone()));
            }
            for other in &others {
                self.unload(other).await?;
            }
            loop {
                if !keep_going() {
                    return Err(RouterError::Canceled);
                }
                if Instant::now() >= deadline {
                    return Err(RouterError::Timeout);
                }
                let next = self.models().await?;
                ours = next
                    .iter()
                    .find(|m| m.id == id)
                    .ok_or(RouterError::ModelMissing)?
                    .state;
                if matches!(ours, ModelState::Loaded | ModelState::Sleeping) {
                    return Ok(false);
                }
                if next.iter().all(|m| m.id == id || !is_active(m.state)) {
                    break;
                }
                let now = Instant::now();
                if now >= deadline {
                    return Err(RouterError::Timeout);
                }
                tokio::time::sleep(timing.poll.min(deadline - now)).await;
            }
        }

        if ours == ModelState::Loading {
            return self
                .wait_for_load(id, false, timing, deadline, keep_going)
                .await;
        }

        self.load(id).await?;
        let loaded = self
            .wait_for_load(id, true, timing, deadline, keep_going)
            .await;
        if matches!(loaded, Err(RouterError::Canceled | RouterError::Timeout)) {
            // This call started the load, so it must not stay in memory unowned.
            let _ = self.unload(id).await;
        }
        loaded
    }

    /// `body` is the full request except `model` and `stream`, which this sets.
    pub async fn chat(
        &self,
        model: &str,
        body: Value,
        limit: Duration,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
        on_event: &mut (dyn FnMut(ChatEvent) + Send),
    ) -> Result<Reply, RouterError> {
        let mut counts = None;
        let Some(call) = trace::generation(model, &body) else {
            return self
                .stream_chat(model, body, limit, keep_going, on_event, &mut counts)
                .await;
        };
        let (mut text, mut thinking) = (String::new(), String::new());
        let result = {
            let mut tap = |event: ChatEvent| {
                match &event {
                    ChatEvent::Text { delta } => text.push_str(delta),
                    ChatEvent::Thinking { delta } => thinking.push_str(delta),
                    _ => {}
                }
                on_event(event);
            };
            self.stream_chat(model, body, limit, keep_going, &mut tap, &mut counts)
                .await
        };
        call.finish(&result, &text, &thinking, counts);
        result
    }

    /// `counts` gets the input and output tokens, when the server says.
    async fn stream_chat(
        &self,
        model: &str,
        body: Value,
        limit: Duration,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
        on_event: &mut (dyn FnMut(ChatEvent) + Send),
        counts: &mut Option<(u64, u64)>,
    ) -> Result<Reply, RouterError> {
        let Value::Object(mut map) = body else {
            return Err(RouterError::Bad);
        };
        map.insert("model".to_string(), Value::String(model.to_string()));
        map.insert("stream".to_string(), Value::Bool(true));
        // Lower than the server's default: answers here are about real data.
        map.insert("temperature".to_string(), serde_json::json!(0.3));
        map.insert(
            "stream_options".to_string(),
            serde_json::json!({ "include_usage": true }),
        );
        let payload = Value::Object(map);

        let deadline = Instant::now() + limit;
        let req = self
            .request(Method::POST, "/v1/chat/completions")?
            .json(&payload);
        let mut resp = {
            let mut send = std::pin::pin!(req.send());
            loop {
                if !keep_going() {
                    return Err(RouterError::Canceled);
                }
                let now = Instant::now();
                if now >= deadline {
                    return Err(RouterError::Timeout);
                }
                let wait = CANCEL_CHECK_INTERVAL.min(deadline - now);
                match tokio::time::timeout(wait, send.as_mut()).await {
                    Ok(res) => break res.map_err(|_| RouterError::Down)?,
                    Err(_) => continue,
                }
            }
        };
        check_status(resp.status())?;

        let mut buf: Vec<u8> = Vec::new();
        let mut think = ThinkFilter::default();
        let mut text = String::new();
        let mut tool_calls: BTreeMap<usize, ToolCall> = BTreeMap::new();
        let mut total_args_bytes: usize = 0;
        let mut thinking_room = MAX_THINKING_BYTES;

        loop {
            let chunk_res = {
                let mut next_chunk = std::pin::pin!(resp.chunk());
                loop {
                    if !keep_going() {
                        return Err(RouterError::Canceled);
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(RouterError::Timeout);
                    }
                    let wait = CANCEL_CHECK_INTERVAL.min(deadline - now);
                    match tokio::time::timeout(wait, next_chunk.as_mut()).await {
                        Ok(res) => break res,
                        Err(_) => continue,
                    }
                }
            };
            let Some(bytes) = chunk_res.map_err(|e| {
                if e.is_decode() {
                    RouterError::Bad
                } else {
                    RouterError::Down
                }
            })?
            else {
                break;
            };
            buf.extend_from_slice(&bytes);

            while let Some(raw_line) = take_line(&mut buf) {
                let line = std::str::from_utf8(&raw_line).map_err(|_| RouterError::Bad)?;
                if line.is_empty() || line.starts_with(':') {
                    continue;
                }
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                if data.is_empty() || data == "[DONE]" {
                    continue;
                }
                let v: Value = serde_json::from_str(data).map_err(|_| RouterError::Bad)?;
                if v.get("error").is_some_and(|e| !e.is_null()) {
                    return Err(RouterError::Bad);
                }
                *counts = tokens_used(&v).or(*counts);

                if let Some(thought) = v
                    .pointer("/choices/0/delta/reasoning_content")
                    .and_then(Value::as_str)
                {
                    let mut end = thought.len().min(thinking_room);
                    while !thought.is_char_boundary(end) {
                        end -= 1;
                    }
                    // Once something is cut off, nothing later is passed on.
                    thinking_room = if end < thought.len() {
                        0
                    } else {
                        thinking_room - end
                    };
                    if end > 0 {
                        on_event(ChatEvent::Thinking {
                            delta: thought[..end].to_string(),
                        });
                    }
                }

                if let Some(content) = v
                    .pointer("/choices/0/delta/content")
                    .and_then(Value::as_str)
                {
                    if !content.is_empty() {
                        let visible = think.push(content);
                        if !visible.is_empty() {
                            if text.len().saturating_add(visible.len()) > MAX_TEXT_BYTES {
                                return Err(RouterError::Bad);
                            }
                            text.push_str(&visible);
                            on_event(ChatEvent::Text { delta: visible });
                        }
                    }
                }

                if let Some(calls) = v
                    .pointer("/choices/0/delta/tool_calls")
                    .and_then(Value::as_array)
                {
                    for tc in calls {
                        let idx = tc
                            .get("index")
                            .and_then(Value::as_u64)
                            .ok_or(RouterError::Bad)?;
                        let idx = usize::try_from(idx).map_err(|_| RouterError::Bad)?;
                        if !tool_calls.contains_key(&idx) && tool_calls.len() >= MAX_TOOL_CALLS {
                            return Err(RouterError::Bad);
                        }
                        let entry = tool_calls.entry(idx).or_insert_with(|| ToolCall {
                            id: String::new(),
                            name: String::new(),
                            arguments: String::new(),
                        });
                        if let Some(id) = tc.get("id").and_then(Value::as_str) {
                            if !id.is_empty() {
                                entry.id = id.to_string();
                            }
                        }
                        if let Some(func) = tc.get("function") {
                            if let Some(name) = func.get("name").and_then(Value::as_str) {
                                if !name.is_empty() {
                                    entry.name = name.to_string();
                                }
                            }
                            if let Some(args) = func.get("arguments").and_then(Value::as_str) {
                                total_args_bytes = total_args_bytes.saturating_add(args.len());
                                if total_args_bytes > MAX_ARGS_BYTES {
                                    return Err(RouterError::Bad);
                                }
                                entry.arguments.push_str(args);
                            }
                        }
                    }
                }
            }
            if buf.len() > MAX_LINE_BYTES {
                return Err(RouterError::Bad);
            }
        }

        let tail = think.finish();
        if !tail.is_empty() {
            if text.len().saturating_add(tail.len()) > MAX_TEXT_BYTES {
                return Err(RouterError::Bad);
            }
            text.push_str(&tail);
            on_event(ChatEvent::Text { delta: tail });
        }

        let text = text.trim().to_string();
        let calls: Vec<ToolCall> = tool_calls.into_values().collect();
        if calls.iter().any(|c| c.name.is_empty()) {
            return Err(RouterError::Bad);
        }
        if text.is_empty() && calls.is_empty() {
            return Err(RouterError::Bad);
        }
        Ok(Reply {
            text,
            tool_calls: calls,
            used: counts.map(|(input, output)| input.saturating_add(output)),
        })
    }

    fn request(&self, method: Method, path: &str) -> Result<reqwest::RequestBuilder, RouterError> {
        let url = self.base.join(path).map_err(|_| RouterError::NotLocal)?;
        let mut req = self.http.request(method, url);
        if let Some(k) = &self.key {
            req = req.header(AUTHORIZATION, format!("Bearer {k}"));
        }
        Ok(req)
    }

    pub async fn load(&self, id: &str) -> Result<(), RouterError> {
        let resp = self
            .request(Method::POST, "/models/load")?
            .timeout(CALL_TIMEOUT)
            .json(&serde_json::json!({ "model": id }))
            .send()
            .await
            .map_err(|_| RouterError::Down)?;
        check_status(resp.status())
    }

    async fn wait_for_load(
        &self,
        id: &str,
        loaded_by_us: bool,
        timing: LoadTiming,
        deadline: Instant,
        keep_going: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<bool, RouterError> {
        loop {
            if !keep_going() {
                return Err(RouterError::Canceled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(RouterError::Timeout);
            }
            tokio::time::sleep(timing.poll.min(deadline - now)).await;
            if !keep_going() {
                return Err(RouterError::Canceled);
            }
            if Instant::now() >= deadline {
                return Err(RouterError::Timeout);
            }
            let list = self.models().await?;
            let state = list
                .iter()
                .find(|m| m.id == id)
                .ok_or(RouterError::ModelMissing)?
                .state;
            match state {
                ModelState::Loaded => return Ok(loaded_by_us),
                ModelState::Failed => return Err(RouterError::LoadFailed),
                ModelState::Unloaded | ModelState::Loading | ModelState::Sleeping => {}
            }
        }
    }
}

fn check_status(status: StatusCode) -> Result<(), RouterError> {
    if status.is_success() {
        Ok(())
    } else if matches!(status.as_u16(), 401 | 403) {
        Err(RouterError::Unauthorized)
    } else {
        Err(RouterError::Bad)
    }
}

pub(crate) fn is_active(state: ModelState) -> bool {
    matches!(
        state,
        ModelState::Loading | ModelState::Loaded | ModelState::Sleeping
    )
}

fn parse_models(v: &Value) -> Result<Vec<ModelInfo>, RouterError> {
    let items = v
        .get("data")
        .and_then(Value::as_array)
        .ok_or(RouterError::Bad)?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(RouterError::Bad)?;
        let status = item.get("status").ok_or(RouterError::Bad)?;
        let state = if status.get("failed").and_then(Value::as_bool) == Some(true) {
            ModelState::Failed
        } else {
            match status.get("value").and_then(Value::as_str) {
                Some("unloaded") => ModelState::Unloaded,
                Some("loading") => ModelState::Loading,
                Some("loaded") => ModelState::Loaded,
                Some("sleeping") => ModelState::Sleeping,
                _ => return Err(RouterError::Bad),
            }
        };
        out.push(ModelInfo {
            id: id.to_string(),
            state,
            context_length: item
                .get("context_length")
                .and_then(Value::as_u64)
                .filter(|&n| n > 0),
        });
    }
    Ok(out)
}

/// Input and output tokens: llama.cpp `timings`, else OpenAI `usage`.
fn tokens_used(v: &Value) -> Option<(u64, u64)> {
    let count = |part: &str, key: &str| v.get(part)?.get(key)?.as_u64();
    let timings = || {
        Some((
            count("timings", "prompt_n")?.saturating_add(count("timings", "cache_n").unwrap_or(0)),
            count("timings", "predicted_n")?,
        ))
    };
    let usage = || {
        Some((
            count("usage", "prompt_tokens")?,
            count("usage", "completion_tokens")?,
        ))
    };
    timings().or_else(usage)
}

fn take_line(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    let pos = buf.iter().position(|&b| b == b'\n')?;
    let mut line: Vec<u8> = buf.drain(..=pos).collect();
    line.pop();
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Some(line)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    #[derive(Debug, Clone)]
    pub(crate) struct Recorded {
        pub(crate) line: String,
        pub(crate) body: String,
    }

    #[derive(Clone)]
    pub(crate) struct Scripted {
        status: &'static str,
        headers: Vec<(&'static str, String)>,
        chunks: Vec<(Duration, Vec<u8>)>,
        chunked: bool,
    }

    impl Scripted {
        pub(crate) fn json(status: &'static str, body: Value) -> Self {
            Self {
                status,
                headers: vec![("content-type", "application/json".to_string())],
                chunks: vec![(Duration::ZERO, body.to_string().into_bytes())],
                chunked: false,
            }
        }

        fn empty(status: &'static str) -> Self {
            Self {
                status,
                headers: Vec::new(),
                chunks: Vec::new(),
                chunked: false,
            }
        }

        pub(crate) fn sse(chunks: Vec<(Duration, Vec<u8>)>) -> Self {
            Self {
                status: "200 OK",
                headers: vec![("content-type", "text/event-stream".to_string())],
                chunks,
                chunked: true,
            }
        }
    }

    async fn read_request(sock: &mut TcpStream) -> Option<(String, Vec<u8>)> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = sock.read(&mut tmp).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
        let request_line = head.lines().next()?.trim_end_matches('\r').to_string();
        let content_len = head
            .lines()
            .skip(1)
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("content-length") {
                    v.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        while buf.len() < header_end + content_len {
            let n = sock.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let body = buf[header_end..(header_end + content_len).min(buf.len())].to_vec();
        Some((request_line, body))
    }

    async fn write_response(sock: &mut TcpStream, resp: &Scripted) {
        let mut head = format!("HTTP/1.1 {}\r\n", resp.status);
        for (k, v) in &resp.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        if resp.chunked {
            head.push_str("transfer-encoding: chunked\r\nconnection: close\r\n\r\n");
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.flush().await;
            for (delay, bytes) in &resp.chunks {
                if !delay.is_zero() {
                    tokio::time::sleep(*delay).await;
                }
                if !bytes.is_empty() {
                    let prefix = format!("{:x}\r\n", bytes.len());
                    let _ = sock.write_all(prefix.as_bytes()).await;
                    let _ = sock.write_all(bytes).await;
                    let _ = sock.write_all(b"\r\n").await;
                    let _ = sock.flush().await;
                }
            }
            let _ = sock.write_all(b"0\r\n\r\n").await;
        } else {
            let len: usize = resp.chunks.iter().map(|(_, b)| b.len()).sum();
            head.push_str(&format!(
                "content-length: {len}\r\nconnection: close\r\n\r\n"
            ));
            let _ = sock.write_all(head.as_bytes()).await;
            for (_, bytes) in &resp.chunks {
                let _ = sock.write_all(bytes).await;
            }
        }
        let _ = sock.flush().await;
    }

    pub(crate) async fn serve(
        responses: Vec<Scripted>,
        fallback: Option<Scripted>,
    ) -> (String, Arc<Mutex<Vec<Recorded>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let rec = recorded.clone();
        let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let Some((line, body)) = read_request(&mut sock).await else {
                    continue;
                };
                rec.lock().unwrap().push(Recorded {
                    line,
                    body: String::from_utf8_lossy(&body).into_owned(),
                });
                let next = queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .or_else(|| fallback.clone())
                    .unwrap_or_else(|| Scripted::empty("500 Internal Server Error"));
                write_response(&mut sock, &next).await;
            }
        });
        (format!("http://{addr}"), recorded)
    }

    pub(crate) fn models_json(entries: &[(&str, &str, bool)]) -> Value {
        let data: Vec<Value> = entries
            .iter()
            .map(|(id, state, failed)| {
                let status = if *failed {
                    json!({ "value": state, "failed": true })
                } else {
                    json!({ "value": state })
                };
                json!({ "id": id, "status": status })
            })
            .collect();
        json!({ "data": data })
    }

    fn fast_timing() -> LoadTiming {
        LoadTiming {
            poll: Duration::from_millis(5),
            limit: Duration::from_millis(500),
        }
    }

    fn always() -> bool {
        true
    }

    #[test]
    fn new_refuses_non_local_and_accepts_loopback() {
        for bad in [
            "http://127.0.0.1.evil.com",
            "http://localhost@evil.com",
            "http://192.168.0.2:8080",
            "https://127.0.0.1",
            "http://[::ffff:1.2.3.4]",
            "http://127.0.0.1:8080/other",
            "http://user:pw@127.0.0.1:8080",
        ] {
            assert_eq!(
                Router::new(bad, None).err(),
                Some(RouterError::NotLocal),
                "{bad}"
            );
        }
        assert!(Router::new("http://127.0.0.1:8080", None).is_ok());
        let from_localhost = Router::new("http://localhost:8080/v1", None).unwrap();
        assert_eq!(from_localhost.base.as_str(), "http://127.0.0.1:8080/");
        assert!(Router::new("http://[::1]:8080", None).is_ok());
    }

    #[tokio::test]
    async fn ensure_loaded_refuses_other_active_model_without_post() {
        for state in ["loaded", "loading", "sleeping"] {
            let (base, recorded) = serve(
                vec![Scripted::json(
                    "200 OK",
                    models_json(&[("other", state, false), ("ours", "unloaded", false)]),
                )],
                None,
            )
            .await;
            let router = Router::new(&base, None).unwrap();
            let err = router
                .ensure_loaded("ours", false, fast_timing(), &always)
                .await
                .unwrap_err();
            assert_eq!(err, RouterError::OtherModelLoaded("other".to_string()));
            let log = recorded.lock().unwrap();
            assert!(
                log.iter().all(|r| !r.line.starts_with("POST ")),
                "unexpected POST for state={state}: {log:?}"
            );
        }
    }

    #[tokio::test]
    async fn ensure_loaded_replace_unloads_before_loading() {
        let (base, recorded) = serve(
            vec![
                Scripted::json(
                    "200 OK",
                    models_json(&[("other", "loaded", false), ("ours", "unloaded", false)]),
                ),
                Scripted::json("200 OK", json!({})),
                Scripted::json(
                    "200 OK",
                    models_json(&[("other", "unloaded", false), ("ours", "unloaded", false)]),
                ),
                Scripted::json("200 OK", json!({})),
                Scripted::json(
                    "200 OK",
                    models_json(&[("other", "unloaded", false), ("ours", "loaded", false)]),
                ),
            ],
            None,
        )
        .await;
        let router = Router::new(&base, None).unwrap();
        let loaded = router
            .ensure_loaded("ours", true, fast_timing(), &always)
            .await
            .unwrap();
        assert!(loaded);
        let log = recorded.lock().unwrap();
        let unload_idx = log
            .iter()
            .position(|r| r.line.starts_with("POST /models/unload "))
            .expect("expected unload POST");
        let load_idx = log
            .iter()
            .position(|r| r.line.starts_with("POST /models/load "))
            .expect("expected load POST");
        assert!(unload_idx < load_idx);
        assert!(log[unload_idx].body.contains("\"other\""));
        assert!(log[load_idx].body.contains("\"ours\""));
    }

    #[tokio::test]
    async fn ensure_loaded_handles_already_loaded_polls_failed_timeout_cancel_and_missing() {
        // Already loaded: no POST, Ok(false).
        let (base, recorded) = serve(
            vec![Scripted::json(
                "200 OK",
                models_json(&[("ours", "loaded", false)]),
            )],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        assert_eq!(
            r.ensure_loaded("ours", false, fast_timing(), &always).await,
            Ok(false)
        );
        assert!(recorded
            .lock()
            .unwrap()
            .iter()
            .all(|r| !r.line.starts_with("POST ")));

        // Nothing loaded: Ok(true) after two polls.
        let (base, recorded) = serve(
            vec![
                Scripted::json("200 OK", models_json(&[("ours", "unloaded", false)])),
                Scripted::json("200 OK", json!({})),
                Scripted::json("200 OK", models_json(&[("ours", "loading", false)])),
                Scripted::json("200 OK", models_json(&[("ours", "loaded", false)])),
            ],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        assert_eq!(
            r.ensure_loaded("ours", false, fast_timing(), &always).await,
            Ok(true)
        );
        assert_eq!(recorded.lock().unwrap().len(), 4);

        // Failed (`failed: true` wins over `value`).
        let (base, _) = serve(
            vec![
                Scripted::json("200 OK", models_json(&[("ours", "unloaded", false)])),
                Scripted::json("200 OK", json!({})),
                Scripted::json("200 OK", models_json(&[("ours", "unloaded", true)])),
            ],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        assert_eq!(
            r.ensure_loaded("ours", false, fast_timing(), &always).await,
            Err(RouterError::LoadFailed)
        );

        // Timeout with 5 ms poll and 40 ms limit.
        let (base, _) = serve(
            vec![
                Scripted::json("200 OK", models_json(&[("ours", "unloaded", false)])),
                Scripted::json("200 OK", json!({})),
            ],
            Some(Scripted::json(
                "200 OK",
                models_json(&[("ours", "loading", false)]),
            )),
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        let timing = LoadTiming {
            poll: Duration::from_millis(5),
            limit: Duration::from_millis(40),
        };
        assert_eq!(
            r.ensure_loaded("ours", false, timing, &always).await,
            Err(RouterError::Timeout)
        );

        // Cancel before first poll after load: the started load is undone.
        let (base, recorded) = serve(
            vec![
                Scripted::json("200 OK", models_json(&[("ours", "unloaded", false)])),
                Scripted::json("200 OK", json!({})),
            ],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        let checks = AtomicUsize::new(0);
        let keep = || checks.fetch_add(1, Ordering::SeqCst) < 1;
        assert_eq!(
            r.ensure_loaded("ours", false, fast_timing(), &keep).await,
            Err(RouterError::Canceled)
        );
        assert!(recorded
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .line
            .starts_with("POST /models/unload "));

        // Missing model.
        let (base, _) = serve(
            vec![Scripted::json(
                "200 OK",
                models_json(&[("other", "unloaded", false)]),
            )],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        assert_eq!(
            r.ensure_loaded("ours", false, fast_timing(), &always).await,
            Err(RouterError::ModelMissing)
        );
    }

    #[tokio::test]
    async fn models_rejects_unknown_status_value() {
        let (base, _) = serve(
            vec![Scripted::json(
                "200 OK",
                json!({ "data": [{ "id": "m1", "status": { "value": "mystery" } }] }),
            )],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        assert_eq!(r.models().await, Err(RouterError::Bad));
    }

    #[tokio::test]
    async fn chat_preserves_split_utf8_character() {
        let frame = b"data: {\"choices\":[{\"delta\":{\"content\":\"caf\xc3\xa9\"}}]}\n\n";
        let split = frame.iter().position(|&b| b == 0xC3).unwrap() + 1;
        let (base, recorded) = serve(
            vec![Scripted::sse(vec![
                (Duration::ZERO, frame[..split].to_vec()),
                (Duration::from_millis(5), frame[split..].to_vec()),
                (Duration::from_millis(5), b"data: [DONE]\n\n".to_vec()),
            ])],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        let mut seen = String::new();
        let reply = r
            .chat(
                "q",
                json!({ "messages": [{ "role": "user", "content": "hi" }] }),
                Duration::from_secs(5),
                &always,
                &mut |e| {
                    if let ChatEvent::Text { delta } = e {
                        seen.push_str(&delta);
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(reply.text, "café");
        assert_eq!(seen, "café");
        assert!(reply.tool_calls.is_empty());

        let log = recorded.lock().unwrap();
        assert_eq!(log[0].line, "POST /v1/chat/completions HTTP/1.1");
        let sent: Value = serde_json::from_str(&log[0].body).unwrap();
        assert_eq!(sent["model"], "q");
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["stream_options"]["include_usage"], true);
        assert_eq!(reply.used, None);
    }

    #[tokio::test]
    async fn chat_hides_think_and_keeps_reasoning_content_apart() {
        let frames = vec![
            (
                Duration::ZERO,
                format!(
                    "data: {}\n\n",
                    json!({"choices":[{"delta":{"reasoning_content":"secret","content":"<thi"}}]})
                )
                .into_bytes(),
            ),
            (
                Duration::from_millis(5),
                format!(
                    "data: {}\n\n",
                    json!({"choices":[{"delta":{"content":"nk>hidden</think>Hel"}}]})
                )
                .into_bytes(),
            ),
            (
                Duration::from_millis(5),
                format!(
                    "data: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"delta":{"content":"lo"}}]})
                )
                .into_bytes(),
            ),
        ];
        let (base, _) = serve(vec![Scripted::sse(frames)], None).await;
        let r = Router::new(&base, None).unwrap();
        let mut seen = String::new();
        let mut thought = String::new();
        let reply = r
            .chat(
                "q",
                json!({ "messages": [] }),
                Duration::from_secs(5),
                &always,
                &mut |e| match e {
                    ChatEvent::Text { delta } => seen.push_str(&delta),
                    ChatEvent::Thinking { delta } => thought.push_str(&delta),
                    other => panic!("unexpected event {other:?}"),
                },
            )
            .await
            .unwrap();
        assert_eq!(reply.text, "Hello");
        assert_eq!(seen, "Hello");
        assert_eq!(thought, "secret");
    }

    async fn one_chat(frames: &[Value]) -> (Reply, Vec<ChatEvent>) {
        let mut body: String = frames.iter().map(|f| format!("data: {f}\n\n")).collect();
        body.push_str("data: [DONE]\n\n");
        let (base, _) = serve(
            vec![Scripted::sse(vec![(Duration::ZERO, body.into_bytes())])],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        let mut events = Vec::new();
        let reply = r
            .chat(
                "q",
                json!({ "messages": [] }),
                Duration::from_secs(5),
                &always,
                &mut |e| events.push(e),
            )
            .await
            .unwrap();
        (reply, events)
    }

    #[tokio::test]
    async fn chat_reads_token_counts_from_timings_or_usage() {
        let text = json!({ "choices": [{ "delta": { "content": "ok" } }], "usage": null });
        let usage = json!({ "prompt_tokens": 100, "completion_tokens": 20 });

        let (reply, _) = one_chat(&[
            text.clone(),
            json!({
                "choices": [],
                "usage": usage,
                "timings": { "prompt_n": 7, "cache_n": 90, "predicted_n": 5 },
            }),
        ])
        .await;
        assert_eq!(reply.used, Some(102));

        let (reply, _) = one_chat(&[text.clone(), json!({ "choices": [], "usage": usage })]).await;
        assert_eq!(reply.used, Some(120));

        let (reply, _) = one_chat(&[
            text,
            json!({ "choices": [], "usage": { "prompt_tokens": "?" }, "timings": {} }),
        ])
        .await;
        assert_eq!(reply.used, None);
    }

    #[tokio::test]
    async fn chat_stops_passing_on_thinking_at_its_cap() {
        let think =
            |text: String| json!({ "choices": [{ "delta": { "reasoning_content": text } }] });
        // Two bytes a character, so the cap falls inside one.
        let (reply, events) = one_chat(&[
            think(format!("a{}", "é".repeat(MAX_THINKING_BYTES / 2))),
            think("more".to_string()),
            json!({ "choices": [{ "delta": { "content": "done" } }] }),
        ])
        .await;
        assert_eq!(reply.text, "done");
        let thought: Vec<&String> = events
            .iter()
            .filter_map(|e| match e {
                ChatEvent::Thinking { delta } => Some(delta),
                _ => None,
            })
            .collect();
        assert_eq!(thought.len(), 1);
        assert_eq!(thought[0].len(), MAX_THINKING_BYTES - 1);
    }

    #[tokio::test]
    async fn models_reads_the_context_length_when_present() {
        let (base, _) = serve(
            vec![Scripted::json(
                "200 OK",
                json!({ "data": [
                    { "id": "a", "status": { "value": "loaded" }, "context_length": 131072 },
                    { "id": "b", "status": { "value": "unloaded" }, "context_length": "big" },
                ] }),
            )],
            None,
        )
        .await;
        let list = Router::new(&base, None).unwrap().models().await.unwrap();
        assert_eq!(list[0].context_length, Some(131072));
        assert_eq!(list[1].context_length, None);
    }

    #[tokio::test]
    async fn chat_joins_parallel_split_tool_calls() {
        let f1 = json!({
            "choices": [{
                "delta": {
                    "tool_calls": [
                        {
                            "index": 0,
                            "id": "c1",
                            "function": { "name": "read", "arguments": "{\"a\":" }
                        },
                        {
                            "index": 1,
                            "id": "c2",
                            "function": { "name": "list", "arguments": "{\"b\":" }
                        }
                    ]
                }
            }]
        });
        let f2 = json!({
            "choices": [{
                "delta": {
                    "tool_calls": [
                        { "index": 0, "function": { "arguments": "1," } },
                        { "index": 1, "function": { "arguments": "2" } }
                    ]
                }
            }]
        });
        let f3 = json!({
            "choices": [{
                "delta": {
                    "tool_calls": [
                        { "index": 0, "function": { "arguments": "\"x\":true}" } },
                        { "index": 1, "function": { "arguments": "}" } }
                    ]
                }
            }]
        });
        let (base, _) = serve(
            vec![Scripted::sse(vec![
                (Duration::ZERO, format!("data: {f1}\n\n").into_bytes()),
                (
                    Duration::from_millis(5),
                    format!("data: {f2}\n\n").into_bytes(),
                ),
                (
                    Duration::from_millis(5),
                    format!("data: {f3}\n\ndata: [DONE]\n\n").into_bytes(),
                ),
            ])],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        let reply = r
            .chat(
                "q",
                json!({ "messages": [] }),
                Duration::from_secs(5),
                &always,
                &mut |_| {},
            )
            .await
            .unwrap();
        assert_eq!(reply.text, "");
        assert_eq!(
            reply.tool_calls,
            vec![
                ToolCall {
                    id: "c1".to_string(),
                    name: "read".to_string(),
                    arguments: "{\"a\":1,\"x\":true}".to_string(),
                },
                ToolCall {
                    id: "c2".to_string(),
                    name: "list".to_string(),
                    arguments: "{\"b\":2}".to_string(),
                },
            ]
        );
    }

    #[tokio::test]
    async fn chat_handles_crlf_error_redirect_and_401() {
        // CRLF lines and comment.
        let crlf = concat!(
            ": ping\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\r\n\r\n",
            "data: [DONE]\r\n\r\n"
        );
        let (base, _) = serve(
            vec![Scripted::sse(vec![(
                Duration::ZERO,
                crlf.as_bytes().to_vec(),
            )])],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        let reply = r
            .chat("q", json!({}), Duration::from_secs(5), &always, &mut |_| {})
            .await
            .unwrap();
        assert_eq!(reply.text, "ok");

        // Error frame.
        let err_frame = b"data: {\"error\":{\"message\":\"boom\"}}\n\n";
        let (base, _) = serve(
            vec![Scripted::sse(vec![(Duration::ZERO, err_frame.to_vec())])],
            None,
        )
        .await;
        let r = Router::new(&base, None).unwrap();
        assert_eq!(
            r.chat("q", json!({}), Duration::from_secs(5), &always, &mut |_| {})
                .await,
            Err(RouterError::Bad)
        );

        // Redirect is not followed.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let target = format!("http://{addr}/redirected");
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let rec = recorded.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let Some((line, body)) = read_request(&mut sock).await else {
                    continue;
                };
                rec.lock().unwrap().push(Recorded {
                    line,
                    body: String::from_utf8_lossy(&body).into_owned(),
                });
                let resp = Scripted {
                    status: "302 Found",
                    headers: vec![("location", target.clone())],
                    chunks: Vec::new(),
                    chunked: false,
                };
                write_response(&mut sock, &resp).await;
            }
        });
        let r = Router::new(&format!("http://{addr}"), None).unwrap();
        assert_eq!(
            r.chat("q", json!({}), Duration::from_secs(5), &always, &mut |_| {})
                .await,
            Err(RouterError::Bad)
        );
        assert_eq!(recorded.lock().unwrap().len(), 1);

        // 401 Unauthorized.
        let (base, _) = serve(vec![Scripted::empty("401 Unauthorized")], None).await;
        let r = Router::new(&base, Some("bad".to_string())).unwrap();
        assert_eq!(
            r.chat("q", json!({}), Duration::from_secs(5), &always, &mut |_| {})
                .await,
            Err(RouterError::Unauthorized)
        );
    }

    #[tokio::test]
    async fn nothing_listening_returns_down() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let r = Router::new(&format!("http://{addr}"), None).unwrap();
        assert_eq!(r.models().await, Err(RouterError::Down));
    }
}
