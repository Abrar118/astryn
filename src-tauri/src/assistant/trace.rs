//! Optional traces of the assistant's model and tool calls, sent to the owner's
//! Langfuse server as OTLP over HTTP with a JSON body. Off unless the owner turns
//! it on. Each span is sent when it ends, and a failed send is only remembered.

use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::Duration;

use regex::Regex;
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;
use time::OffsetDateTime;

use super::router::{Reply, RouterError};
use crate::db;
use crate::secrets::{SecretError, SecretStore};

const ENABLED_KEY: &str = "langfuse_enabled";
const HOST_KEY: &str = "langfuse_host";
const PUBLIC_ACCOUNT: &str = "langfuse_public_key";
const SECRET_ACCOUNT: &str = "langfuse_secret_key";
const DEFAULT_HOST: &str = "https://cloud.langfuse.com";
const PATH: &str = "/api/public/otel/v1/traces";
const INPUT: &str = "langfuse.observation.input";
const OUTPUT: &str = "langfuse.observation.output";
const STATUS_MESSAGE: &str = "langfuse.observation.status_message";
/// Cap of each input and output.
const MAX_CHARS: usize = 200_000;
const SEND_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone)]
struct Config {
    url: Url,
    public: String,
    secret: String,
}

static CONFIG: RwLock<Option<Config>> = RwLock::new(None);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);

static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
        r".*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
    ))
    .expect("valid pattern")
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(bearer )[A-Za-z0-9._~+/=-]{8,}").expect("valid pattern"));
// What comes before may be a JSON escape such as `\n`, so `\b` would not do.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(^|\\[nrt]|[^A-Za-z0-9])",
        r"(?:sk-|pk-lf-|ghp_|gho_|github_pat_|glpat-|xoxb-|xoxp-|AIza|ya29\.)",
        r"[A-Za-z0-9_.-]{8,}",
    ))
    .expect("valid pattern")
});
static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)((?:password|api_key|token)=)(?:(\\*["'])[^"'\\\r\n]+|[^\s"'&\\]+)"#)
        .expect("valid pattern")
});

// `"password": "…"`, also when the JSON is itself inside a string (\\" quotes).
static FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)((?:password|secret|api_?key|token)\\*["']\s*:\s*\\*["'])[^"'\\\r\n]+"#)
        .expect("valid pattern")
});

struct Run {
    config: Config,
    name: &'static str,
    session: Option<String>,
    trace_id: String,
    root_id: String,
}

tokio::task_local! {
    static RUN: Arc<Run>;
}

struct Span {
    id: String,
    parent: Option<String>,
    name: String,
    start: i128,
    attributes: Vec<(&'static str, String)>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub enabled: bool,
    pub host: String,
    pub public_key: String,
    pub has_secret_key: bool,
    pub last_error: Option<String>,
}

pub fn now() -> i128 {
    OffsetDateTime::now_utc().unix_timestamp_nanos()
}

fn random_hex<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    // An id of zeros only loses this trace; it never fails the assistant.
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Takes credentials out of what is about to be sent.
fn mask(text: &str) -> String {
    let text = PRIVATE_KEY.replace_all(text, "[masked]");
    let text = BEARER.replace_all(&text, "${1}[masked]");
    let text = TOKEN.replace_all(&text, "${1}[masked]");
    let text = ASSIGNED.replace_all(&text, "${1}${2}[masked]");
    FIELD.replace_all(&text, "${1}[masked]").into_owned()
}

fn cap(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(MAX_CHARS) {
        text.truncate(end);
    }
    text
}

fn endpoint(host: &str) -> Result<Url, String> {
    let bad = || "Use an https address, or http on this computer only.".to_string();
    let url = Url::parse(host.trim()).map_err(|_| bad())?;
    let name = url.host_str().ok_or_else(bad)?;
    let loopback = name == "localhost"
        || name.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
        || name
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<Ipv6Addr>().ok())
            .is_some_and(|ip| ip.is_loopback());
    let allowed = url.scheme() == "https" || (url.scheme() == "http" && loopback);
    if !allowed
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(bad());
    }
    Url::parse(&format!("{}{PATH}", url.as_str().trim_end_matches('/'))).map_err(|_| bad())
}

/// The request for one span. Everything free-form is masked and capped here.
fn payload(run: &Run, span: Span, end: i128) -> Value {
    let mut attributes = span.attributes;
    attributes.push(("langfuse.trace.name", run.name.to_string()));
    if let Some(session) = &run.session {
        attributes.push(("langfuse.session.id", session.clone()));
    }
    let mut status = json!({});
    if let Some(message) = span.error {
        status = json!({ "code": 2, "message": cap(mask(&message)) });
        attributes.push(("langfuse.observation.level", "ERROR".to_string()));
        attributes.push((STATUS_MESSAGE, message));
    }
    let attributes: Vec<Value> = attributes
        .into_iter()
        .map(|(key, value)| {
            let value = if [INPUT, OUTPUT, STATUS_MESSAGE].contains(&key) {
                cap(mask(&value))
            } else {
                value
            };
            json!({ "key": key, "value": { "stringValue": value } })
        })
        .collect();
    let mut out = json!({
        "traceId": run.trace_id,
        "spanId": span.id,
        "name": span.name,
        "kind": 1,
        "startTimeUnixNano": span.start.to_string(),
        "endTimeUnixNano": end.to_string(),
        "attributes": attributes,
        "status": status,
    });
    if let Some(parent) = span.parent {
        out["parentSpanId"] = Value::String(parent);
    }
    json!({
        "resourceSpans": [{
            "resource": { "attributes": [
                { "key": "service.name", "value": { "stringValue": "astryn" } }
            ] },
            "scopeSpans": [{ "scope": { "name": "astryn" }, "spans": [out] }]
        }]
    })
}

/// The HTTP status of an accepted send, else what went wrong.
async fn post(config: &Config, body: &Value) -> Result<u16, String> {
    let down = |_| "Couldn't reach Langfuse.".to_string();
    let mut builder = Client::builder()
        .redirect(Policy::none())
        .timeout(SEND_TIMEOUT);
    if config.url.scheme() == "http" {
        builder = builder.no_proxy();
    }
    let response = builder
        .build()
        .map_err(down)?
        .post(config.url.clone())
        .basic_auth(&config.public, Some(&config.secret))
        .header("x-langfuse-ingestion-version", "4")
        .json(body)
        .send()
        .await
        .map_err(down)?;
    let status = response.status();
    if status.is_success() {
        Ok(status.as_u16())
    } else {
        Err(format!("Langfuse answered HTTP {}.", status.as_u16()))
    }
}

fn set_last_error(error: Option<String>) {
    *LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = error;
}

/// Sends in the background, so the assistant never waits for Langfuse.
fn dispatch(run: Arc<Run>, span: Span) {
    let end = now();
    tokio::spawn(async move {
        let body = payload(&run, span, end);
        if let Err(error) = post(&run.config, &body).await {
            set_last_error(Some(error));
        }
    });
}

fn child(run: &Run, name: &str, start: i128) -> Span {
    Span {
        id: random_hex::<8>(),
        parent: Some(run.root_id.clone()),
        name: name.to_string(),
        start,
        attributes: Vec::new(),
        error: None,
    }
}

fn new_run(config: Config, name: &'static str, session: Option<String>) -> Run {
    Run {
        config,
        name,
        session,
        trace_id: random_hex::<16>(),
        root_id: random_hex::<8>(),
    }
}

fn root(run: &Run, start: i128, input: String) -> Span {
    Span {
        id: run.root_id.clone(),
        parent: None,
        name: run.name.to_string(),
        start,
        attributes: vec![
            ("langfuse.observation.type", "agent".to_string()),
            (INPUT, input),
        ],
        error: None,
    }
}

fn current() -> Option<Config> {
    // Tests pass their own settings to `run_with`.
    if cfg!(test) {
        return None;
    }
    CONFIG.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// One trace around `work`. Model and tool calls made inside it become its
/// children. `input` is the owner's message or a one-line description of the task.
pub async fn run<T>(
    name: &'static str,
    session: Option<String>,
    input: String,
    work: impl Future<Output = Result<T, String>>,
    output: impl FnOnce(&T) -> String,
) -> Result<T, String> {
    run_with(current(), name, session, input, work, output).await
}

async fn run_with<T>(
    config: Option<Config>,
    name: &'static str,
    session: Option<String>,
    input: String,
    work: impl Future<Output = Result<T, String>>,
    output: impl FnOnce(&T) -> String,
) -> Result<T, String> {
    let Some(config) = config else {
        return work.await;
    };
    let run = Arc::new(new_run(config, name, session));
    let mut span = root(&run, now(), input);
    let result = RUN.scope(run.clone(), work).await;
    match &result {
        Ok(value) => span.attributes.push((OUTPUT, output(value))),
        Err(error) => span.error = Some(error.clone()),
    }
    dispatch(run, span);
    result
}

/// One model call that is under way.
pub struct Generation {
    run: Arc<Run>,
    span: Span,
}

/// `None` outside a run, so that tracing costs nothing when it is off.
pub fn generation(model: &str, body: &Value) -> Option<Generation> {
    let run = RUN.try_with(Arc::clone).ok()?;
    let mut span = child(&run, "model call", now());
    let mut input = json!({ "messages": body.get("messages") });
    if let Some(tools) = body.get("tools") {
        input["tools"] = tools.clone();
    }
    span.attributes = vec![
        ("langfuse.observation.type", "generation".to_string()),
        ("langfuse.observation.model.name", model.to_string()),
        (INPUT, input.to_string()),
    ];
    Some(Generation { run, span })
}

impl Generation {
    /// `text` is what had arrived, which is all there is when the call failed.
    /// `counts` are the input and output tokens, when the server says.
    pub fn finish(
        mut self,
        result: &Result<Reply, RouterError>,
        text: &str,
        thinking: &str,
        counts: Option<(u64, u64)>,
    ) {
        let calls: Vec<Value> = result
            .iter()
            .flat_map(|reply| &reply.tool_calls)
            .map(|c| json!({ "id": c.id, "name": c.name, "arguments": c.arguments }))
            .collect();
        let text = result.as_ref().map_or(text, |reply| &reply.text);
        let output = json!({ "text": text, "thinking": thinking, "tool_calls": calls });
        self.span.attributes.push((OUTPUT, output.to_string()));
        if let Some((input, output)) = counts {
            self.span.attributes.push((
                "langfuse.observation.usage_details",
                json!({ "input": input, "output": output }).to_string(),
            ));
        }
        self.span.error = result.as_ref().err().map(ToString::to_string);
        dispatch(self.run, self.span);
    }
}

/// One finished tool call that started at `start`.
pub fn tool(name: &str, arguments: &str, start: i128, result: &str, ok: bool) {
    let Ok(run) = RUN.try_with(Arc::clone) else {
        return;
    };
    let kind = if name.starts_with("search_") || name.starts_with("read_") {
        "retriever"
    } else {
        "tool"
    };
    let mut span = child(&run, name, start);
    span.attributes = vec![
        ("langfuse.observation.type", kind.to_string()),
        (INPUT, arguments.to_string()),
        (OUTPUT, result.to_string()),
    ];
    span.error = (!ok).then(|| result.to_string());
    dispatch(run, span);
}

async fn secret(store: &Arc<dyn SecretStore>, account: &'static str) -> Result<String, String> {
    let store = store.clone();
    tokio::task::spawn_blocking(move || store.get(account))
        .await
        .map_err(|_| "Internal error.".to_string())?
        .map(Option::unwrap_or_default)
        .map_err(|_| "Could not access secure storage.".to_string())
}

async fn keychain(
    store: &Arc<dyn SecretStore>,
    work: impl FnOnce(&dyn SecretStore) -> Result<(), SecretError> + Send + 'static,
) -> Result<(), String> {
    let store = store.clone();
    tokio::task::spawn_blocking(move || work(store.as_ref()))
        .await
        .map_err(|_| "Internal error.".to_string())?
        .map_err(|_| "Could not access secure storage.".to_string())
}

async fn setting(pool: &SqlitePool, key: &str) -> Result<Option<String>, String> {
    db::load_setting(pool, key)
        .await
        .map_err(|_| "Internal error.".to_string())
}

async fn put_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<(), String> {
    db::save_setting(pool, key, value)
        .await
        .map_err(|_| "Internal error.".to_string())
}

async fn saved_host(pool: &SqlitePool) -> Result<String, String> {
    Ok(setting(pool, HOST_KEY)
        .await?
        .unwrap_or_else(|| DEFAULT_HOST.to_string()))
}

pub async fn status(pool: &SqlitePool, store: &Arc<dyn SecretStore>) -> Result<Status, String> {
    Ok(Status {
        enabled: setting(pool, ENABLED_KEY).await?.as_deref() == Some("true"),
        host: saved_host(pool).await?,
        public_key: secret(store, PUBLIC_ACCOUNT).await?,
        has_secret_key: !secret(store, SECRET_ACCOUNT).await?.is_empty(),
        last_error: LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    })
}

/// The saved host and keys, whether tracing is on or not.
async fn saved_config(pool: &SqlitePool, store: &Arc<dyn SecretStore>) -> Result<Config, String> {
    let url = endpoint(&saved_host(pool).await?)?;
    let public = secret(store, PUBLIC_ACCOUNT).await?;
    let secret = secret(store, SECRET_ACCOUNT).await?;
    if public.is_empty() || secret.is_empty() {
        return Err("Save both keys first.".to_string());
    }
    Ok(Config {
        url,
        public,
        secret,
    })
}

/// Reads the settings into memory. Called at app start and after every change.
pub async fn load(pool: &SqlitePool, store: &Arc<dyn SecretStore>) {
    let enabled = matches!(setting(pool, ENABLED_KEY).await, Ok(Some(v)) if v == "true");
    let config = if enabled {
        saved_config(pool, store).await.ok()
    } else {
        None
    };
    *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = config;
}

/// Stops tracing at once, for when the stored settings are being removed.
pub fn forget() {
    *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = None;
    set_last_error(None);
}

/// An empty key keeps the stored one.
pub async fn save(
    pool: &SqlitePool,
    store: &Arc<dyn SecretStore>,
    enabled: bool,
    host: &str,
    public_key: &str,
    secret_key: &str,
) -> Result<Status, String> {
    let host = match host.trim().trim_end_matches('/') {
        "" => DEFAULT_HOST,
        host => host,
    };
    endpoint(host)?;
    let public = public_key.trim().to_string();
    let private = secret_key.trim().to_string();
    let missing_public = public.is_empty() && secret(store, PUBLIC_ACCOUNT).await?.is_empty();
    let missing_secret = private.is_empty() && secret(store, SECRET_ACCOUNT).await?.is_empty();
    if enabled && (missing_public || missing_secret) {
        return Err("Save both keys first.".to_string());
    }
    keychain(store, move |s| {
        if !public.is_empty() {
            s.set(PUBLIC_ACCOUNT, &public)?;
        }
        if !private.is_empty() {
            s.set(SECRET_ACCOUNT, &private)?;
        }
        Ok(())
    })
    .await?;
    put_setting(pool, HOST_KEY, host).await?;
    put_setting(pool, ENABLED_KEY, if enabled { "true" } else { "false" }).await?;
    set_last_error(None);
    load(pool, store).await;
    status(pool, store).await
}

/// Deletes both keys and turns tracing off.
pub async fn remove_keys(
    pool: &SqlitePool,
    store: &Arc<dyn SecretStore>,
) -> Result<Status, String> {
    forget();
    put_setting(pool, ENABLED_KEY, "false").await?;
    keychain(store, delete_keys).await?;
    status(pool, store).await
}

pub fn delete_keys(store: &dyn SecretStore) -> Result<(), SecretError> {
    store.delete(PUBLIC_ACCOUNT)?;
    store.delete(SECRET_ACCOUNT)
}

pub async fn delete_settings(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2)")
        .bind(ENABLED_KEY)
        .bind(HOST_KEY)
        .execute(pool)
        .await?;
    Ok(())
}

/// Sends one small trace with the saved settings and says how it went.
pub async fn send_test(pool: &SqlitePool, store: &Arc<dyn SecretStore>) -> Result<String, String> {
    let run = new_run(saved_config(pool, store).await?, "test", None);
    let span = root(&run, now(), "Test trace from Astryn.".to_string());
    let code = post(&run.config, &payload(&run, span, now())).await?;
    set_last_error(None);
    Ok(format!("Langfuse accepted the test trace (HTTP {code})."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::router::tests::{serve, Scripted};
    use crate::assistant::router::Router;
    use crate::commands::test_state;
    use crate::modules::ModuleId;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    /// A fake Langfuse that hands over each request as head and body.
    async fn langfuse(status: &'static str) -> (String, mpsc::UnboundedReceiver<(String, Value)>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    if let Ok(body) = serde_json::from_slice(&buf[end + 4..]) {
                        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                        let _ = tx.send((head, body));
                        break;
                    }
                }
                let reply =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        (base, rx)
    }

    fn config(host: &str) -> Config {
        Config {
            url: endpoint(host).unwrap(),
            public: "pk".into(),
            secret: "sk".into(),
        }
    }

    fn span_of(body: &Value) -> &Value {
        &body["resourceSpans"][0]["scopeSpans"][0]["spans"][0]
    }

    fn attr<'a>(span: &'a Value, key: &str) -> Option<&'a str> {
        span["attributes"]
            .as_array()?
            .iter()
            .find(|a| a["key"] == key)?["value"]["stringValue"]
            .as_str()
    }

    #[test]
    fn json_password_fields_are_masked() {
        let out = mask(
            r#"{"password": "hunter2", "a": "{\\"access_token\\":\\"abc123\\"}", "tokens": 5}"#,
        );
        assert!(!out.contains("hunter2") && !out.contains("abc123"), "{out}");
        assert!(out.contains("\"tokens\": 5"), "{out}");
    }

    #[test]
    fn only_https_or_loopback_hosts_are_allowed() {
        assert_eq!(
            endpoint("https://us.cloud.langfuse.com/").unwrap().as_str(),
            "https://us.cloud.langfuse.com/api/public/otel/v1/traces"
        );
        for ok in [
            "http://127.0.0.1:3000",
            "http://localhost:3000",
            "http://[::1]:3000",
        ] {
            assert!(endpoint(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://cloud.langfuse.com",
            "https://user:pass@cloud.langfuse.com",
            "https://cloud.langfuse.com/?a=1",
            "ftp://127.0.0.1",
            "cloud.langfuse.com",
        ] {
            assert!(endpoint(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn credentials_are_masked_and_the_rest_is_kept() {
        for secret in [
            "-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----",
            "sk-abcdefgh12345678",
            "pk-lf-1234abcd-5678",
            "sk-lf-1234abcd-5678",
            "ghp_abcdefgh12345678",
            "gho_abcdefgh12345678",
            "github_pat_abcdefgh_12345678",
            "glpat-abcdefgh12345678",
            "xoxb-1234-5678-abcd",
            "xoxp-1234-5678-abcd",
            "AIzaSyAbcdefgh12345678",
            "ya29.a0abcdefgh12345678",
        ] {
            let plain = format!("see {secret} there");
            assert_eq!(mask(&plain), "see [masked] there", "{secret}");
            // As it looks inside serialized JSON, right after a line break.
            let serialized = json!({ "text": format!("key:\n{secret}") }).to_string();
            assert!(mask(&serialized).contains("key:\\n[masked]"), "{secret}");
        }
        assert_eq!(
            mask("Authorization: Bearer abc.def-ghi123"),
            "Authorization: Bearer [masked]"
        );
        assert_eq!(
            mask("a?token=abc123&api_key=xyz password=\"two words\" end"),
            "a?token=[masked]&api_key=[masked] password=\"[masked]\" end"
        );
        let ordinary = "The task-management and risk-assessment notes, bearer of news.";
        assert_eq!(mask(ordinary), ordinary);
    }

    #[test]
    fn payload_masks_marks_errors_and_is_capped() {
        let run = new_run(
            config(DEFAULT_HOST),
            "chat-response",
            Some("channel-3".into()),
        );
        let mut span = child(&run, "get_mail", 5);
        span.attributes.push((INPUT, "é".repeat(MAX_CHARS + 5)));
        span.error = Some("bad token=abc".into());
        let body = payload(&run, span, 9);
        let span = span_of(&body);
        assert_eq!(span["parentSpanId"], run.root_id.as_str());
        assert_eq!(span["startTimeUnixNano"], "5");
        assert_eq!(span["endTimeUnixNano"], "9");
        assert_eq!(span["status"]["code"], 2);
        assert_eq!(span["status"]["message"], "bad token=[masked]");
        assert_eq!(attr(span, STATUS_MESSAGE), Some("bad token=[masked]"));
        assert_eq!(attr(span, "langfuse.observation.level"), Some("ERROR"));
        assert_eq!(attr(span, "langfuse.session.id"), Some("channel-3"));
        assert_eq!(attr(span, INPUT).unwrap().chars().count(), MAX_CHARS);
    }

    #[tokio::test]
    async fn a_run_sends_its_model_call_tool_calls_and_root() {
        let (host, mut seen) = langfuse("200 OK").await;
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hmm\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":2}}\n\n",
            "data: [DONE]\n\n",
        );
        let (llama, _) = serve(
            vec![Scripted::sse(vec![(Duration::ZERO, sse.into())])],
            None,
        )
        .await;
        let router = Router::new(&llama, None).unwrap();
        let mut events = 0;
        let work = async {
            let body = json!({ "messages": [{ "role": "user", "content": "hi" }] });
            let reply = router
                .chat("q", body, Duration::from_secs(5), &|| true, &mut |_| {
                    events += 1;
                })
                .await
                .map_err(|e| e.to_string())?;
            tool("get_mail", "{}", now(), "no such mail", false);
            tool("search_docs", "{}", now(), "found", true);
            Ok(reply.text)
        };
        let answer = run_with(
            Some(config(&host)),
            "chat-response",
            Some("channel-1".into()),
            "hi".to_string(),
            work,
            String::clone,
        )
        .await
        .unwrap();
        assert_eq!(answer, "hello");
        assert_eq!(events, 2);

        let mut spans = Vec::new();
        for _ in 0..4 {
            let (head, body) = tokio::time::timeout(Duration::from_secs(5), seen.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(head.starts_with("POST /api/public/otel/v1/traces "));
            let head = head.to_lowercase();
            assert!(head.contains("authorization: basic "));
            assert!(head.contains("x-langfuse-ingestion-version: 4"));
            let span = span_of(&body).clone();
            assert_eq!(attr(&span, "langfuse.session.id"), Some("channel-1"));
            assert_eq!(attr(&span, "langfuse.trace.name"), Some("chat-response"));
            spans.push(span);
        }
        let find = |kind: &str| {
            spans
                .iter()
                .find(|s| attr(s, "langfuse.observation.type") == Some(kind))
                .unwrap()
        };
        let (root, model) = (find("agent"), find("generation"));
        let (call, lookup) = (find("tool"), find("retriever"));
        for span in [model, call, lookup] {
            assert_eq!(span["traceId"], root["traceId"]);
            assert_eq!(span["parentSpanId"], root["spanId"]);
        }
        assert_eq!(attr(root, INPUT), Some("hi"));
        assert_eq!(attr(root, OUTPUT), Some("hello"));
        assert_eq!(attr(model, "langfuse.observation.model.name"), Some("q"));
        assert_eq!(
            attr(model, "langfuse.observation.usage_details"),
            Some(r#"{"input":7,"output":2}"#)
        );
        let output = attr(model, OUTPUT).unwrap();
        assert!(output.contains("hello") && output.contains("hmm"));
        assert_eq!(attr(call, STATUS_MESSAGE), Some("no such mail"));
    }

    #[tokio::test]
    async fn settings_keep_the_secret_out_and_the_test_send_reports_the_status() {
        let (_dir, state) = test_state(&[ModuleId::Llm]).await;
        let (pool, store) = (&state.pool, &state.secret_store);
        assert!(save(pool, store, true, "", "", "").await.is_err());
        let (host, _seen) = langfuse("401 Unauthorized").await;
        let saved = save(pool, store, false, &host, "pk", "sk-secret")
            .await
            .unwrap();
        assert!(saved.has_secret_key);
        assert!(!serde_json::to_string(&saved).unwrap().contains("sk-secret"));
        assert_eq!(
            send_test(pool, store).await,
            Err("Langfuse answered HTTP 401.".to_string())
        );
        let removed = remove_keys(pool, store).await.unwrap();
        assert!(!removed.has_secret_key && removed.public_key.is_empty());
    }
}
