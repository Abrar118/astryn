//! Loopback HTTP/1 server lifecycle for phone access.
//! Runs on `127.0.0.1:47822` only, bounded to 32 connections with header and body timeouts.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use sqlx::SqlitePool;
use tauri::{AppHandle, EventId, Listener, Manager};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::task::{JoinHandle, JoinSet};

use super::events::{stopped, Events, PhoneEvent};
use super::guard;
use super::pairing::Pairing;
use super::push;
use super::routes::{self, Assets, Backend, PhoneCtx, TauriAssets, TauriBackend};
use crate::assistant::{approvals, engine, schedule};
use crate::commands::AppState;
use crate::db;
use crate::modules::ModuleId;

pub const DEFAULT_PORT: u16 = 47822;
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_CONNECTIONS: usize = 32;
pub const PHONE_ENABLED_KEY: &str = "phone_enabled";
pub const PHONE_HOST_KEY: &str = "phone_host";
const STOP_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneSettings {
    pub enabled: bool,
    pub host: String,
}

pub async fn load_settings(pool: &SqlitePool) -> Result<PhoneSettings, sqlx::Error> {
    let enabled = db::load_setting(pool, PHONE_ENABLED_KEY)
        .await?
        .is_some_and(|v| matches!(v.trim(), "true" | "1"));
    let host = db::load_setting(pool, PHONE_HOST_KEY)
        .await?
        .unwrap_or_default()
        .trim()
        .to_string();
    Ok(PhoneSettings { enabled, host })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerStatus {
    pub listening: bool,
    pub port_in_use: bool,
    pub host: Option<String>,
}

struct Running {
    host: String,
    shutdown_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
    events: Arc<Events>,
    pusher: Option<Arc<push::Pusher>>,
    vapid: Option<Arc<push::Vapid>>,
    listeners: Vec<EventId>,
}

#[derive(Default)]
pub struct PhoneServer {
    pub pairing: Arc<Pairing>,
    apply_lock: tokio::sync::Mutex<()>,
    running: Mutex<Option<Running>>,
    status: Mutex<ServerStatus>,
}

impl PhoneServer {
    pub fn status(&self) -> ServerStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Starts or stops the server to match the current module, assistant, and phone settings.
    pub async fn apply(&self, app: &AppHandle) {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_PORT));
        self.apply_at(app, addr).await;
    }

    async fn apply_at(&self, app: &AppHandle, addr: SocketAddr) {
        let _guard = self.apply_lock.lock().await;

        let desired_host = {
            let state = app.state::<AppState>();
            if !state.module_active(ModuleId::Llm) {
                None
            } else {
                let assistant_on = engine::load_settings(&state.pool)
                    .await
                    .is_ok_and(|s| s.enabled);
                if !assistant_on {
                    None
                } else {
                    match load_settings(&state.pool).await {
                        Ok(s) if s.enabled && guard::valid_host(&s.host) => Some(s.host),
                        _ => None,
                    }
                }
            }
        };

        let Some(host) = desired_host else {
            self.stop_locked(Some(app)).await;
            return;
        };

        let already_matches = {
            let guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().is_some_and(|r| r.host == host)
        };
        if already_matches {
            return;
        }

        self.stop_locked(Some(app)).await;

        let (pool, secret_store) = {
            let state = app.state::<AppState>();
            (state.pool.clone(), state.secret_store.clone())
        };
        let listener = match TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(err) => {
                *self.status.lock().unwrap_or_else(|e| e.into_inner()) = ServerStatus {
                    listening: false,
                    port_in_use: err.kind() == std::io::ErrorKind::AddrInUse,
                    host: Some(host),
                };
                return;
            }
        };

        let vapid = push::load_or_create(secret_store).await.ok().map(Arc::new);
        let pusher = push::Pusher::new().ok().map(Arc::new);
        let events = Events::new_for_pool(&pool);
        events.seed_pending_approval_id(&pool).await;

        let listeners = register_listeners(app, &pool, &events, pusher.clone(), vapid.clone());
        let backend: Arc<dyn Backend> = Arc::new(TauriBackend::new(app.clone(), pool.clone()));
        let assets: Arc<dyn Assets> = Arc::new(TauriAssets::new(app.clone()));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let ctx = Arc::new(PhoneCtx {
            expected_origin: format!("https://{host}"),
            host: host.clone(),
            pool,
            pairing: Arc::clone(&self.pairing),
            events: Arc::clone(&events),
            shutdown_rx: shutdown_rx.clone(),
            backend,
            assets,
            vapid: vapid.clone(),
        });
        let router = routes::build_router(ctx);
        let task = tokio::spawn(accept_loop(listener, router, shutdown_rx));

        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = Some(Running {
            host: host.clone(),
            shutdown_tx,
            task,
            events,
            pusher,
            vapid,
            listeners,
        });
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = ServerStatus {
            listening: true,
            port_in_use: false,
            host: Some(host),
        };
    }

    pub async fn stop(&self) {
        let _guard = self.apply_lock.lock().await;
        self.stop_locked(None).await;
    }

    async fn stop_locked(&self, app: Option<&AppHandle>) {
        let prev = self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = ServerStatus::default();
        if let Some(running) = prev {
            if let Some(app) = app {
                for id in running.listeners {
                    app.unlisten(id);
                }
            }
            let _ = running.shutdown_tx.send(true);
            running.events.end_all();
            let mut task = running.task;
            if tokio::time::timeout(STOP_WAIT, &mut task).await.is_err() {
                task.abort();
                let _ = tokio::time::timeout(STOP_WAIT, &mut task).await;
            }
        }
    }

    /// Sends wake-up pushes for a scheduled brief or due reminder when the server is running.
    pub async fn push_scheduled(&self, pool: &SqlitePool) {
        let target = {
            let guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(|r| {
                let pusher = r.pusher.as_ref()?.clone();
                let vapid = r.vapid.as_ref()?.clone();
                Some((Arc::clone(&r.events), pusher, vapid))
            })
        };
        let Some((events, pusher, vapid)) = target else {
            return;
        };
        events
            .send_pushes(pool, &pusher, &vapid, Instant::now())
            .await;
    }

    #[cfg(test)]
    pub async fn start_for_test(
        &self,
        addr: SocketAddr,
        host: String,
        pool: SqlitePool,
        backend: Arc<dyn Backend>,
        assets: Arc<dyn Assets>,
        vapid: Option<Arc<push::Vapid>>,
        pusher: Option<Arc<push::Pusher>>,
    ) -> std::io::Result<(SocketAddr, Arc<Events>)> {
        let _guard = self.apply_lock.lock().await;
        self.stop_locked(None).await;

        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        let events = Events::new_for_pool(&pool);
        events.seed_pending_approval_id(&pool).await;
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let ctx = Arc::new(PhoneCtx {
            expected_origin: format!("https://{host}"),
            host: host.clone(),
            pool,
            pairing: Arc::clone(&self.pairing),
            events: Arc::clone(&events),
            shutdown_rx: shutdown_rx.clone(),
            backend,
            assets,
            vapid: vapid.clone(),
        });
        let router = routes::build_router(ctx);
        let task = tokio::spawn(accept_loop(listener, router, shutdown_rx));

        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = Some(Running {
            host: host.clone(),
            shutdown_tx,
            task,
            events: Arc::clone(&events),
            pusher,
            vapid,
            listeners: Vec::new(),
        });
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = ServerStatus {
            listening: true,
            port_in_use: false,
            host: Some(host),
        };
        Ok((local_addr, events))
    }
}

fn register_listeners(
    app: &AppHandle,
    pool: &SqlitePool,
    events: &Arc<Events>,
    pusher: Option<Arc<push::Pusher>>,
    vapid: Option<Arc<push::Vapid>>,
) -> Vec<EventId> {
    let pool_for_approvals = pool.clone();
    let events_for_approvals = Arc::clone(events);
    let approvals_id = app.listen_any(approvals::APPROVALS_CHANGED_EVENT, move |_| {
        let pool = pool_for_approvals.clone();
        let events = Arc::clone(&events_for_approvals);
        let pusher = pusher.clone();
        let vapid = vapid.clone();
        tauri::async_runtime::spawn(async move {
            events
                .handle_approvals_changed(
                    &pool,
                    pusher.as_deref(),
                    vapid.as_deref(),
                    Instant::now(),
                )
                .await;
        });
    });

    let events_for_brief = Arc::clone(events);
    let brief_id = app.listen_any(schedule::BRIEF_CHANGED_EVENT, move |_| {
        events_for_brief.send(PhoneEvent::Brief);
    });

    let events_for_news = Arc::clone(events);
    let news_id = app.listen_any(crate::news::refresh::CHANGED_EVENT, move |_| {
        events_for_news.send(PhoneEvent::News);
    });

    vec![approvals_id, brief_id, news_id]
}

async fn accept_loop(
    listener: TcpListener,
    router: axum::Router,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = stopped(&mut shutdown_rx) => break,
            accepted = listener.accept() => {
                while conns.try_join_next().is_some() {}
                let Ok((stream, _)) = accepted else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let Ok(permit) = slots.clone().try_acquire_owned() else {
                    drop(stream);
                    continue;
                };
                let router = router.clone();
                let mut conn_shutdown = shutdown_rx.clone();
                conns.spawn(async move {
                    serve_connection(stream, router, &mut conn_shutdown).await;
                    drop(permit);
                });
            }
        }
    }
    drop(listener);
    conns.abort_all();
    let _ = tokio::time::timeout(STOP_WAIT, async {
        while conns.join_next().await.is_some() {}
    })
    .await;
}

async fn serve_connection(
    stream: TcpStream,
    router: axum::Router,
    shutdown_rx: &mut watch::Receiver<bool>,
) {
    let io = TokioIo::new(stream);
    let service = TowerToHyperService::new(router);
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT);
    let conn = builder.serve_connection(io, service);
    tokio::pin!(conn);
    tokio::select! {
        biased;
        _ = stopped(shutdown_rx) => {}
        _ = &mut conn => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures_util::future::BoxFuture;
    use serde_json::{json, Value};
    use time::Duration as TimeDuration;
    use time::OffsetDateTime;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::assistant::router::ChatEvent;
    use crate::assistant::store as assistant_store;
    use crate::assistant::triage::RankedItem;
    use crate::commands::assistant::{
        assistant_history_logic, assistant_status_logic, cancel_chat_logic,
        complete_assistant_reminder_logic, label_attention_logic, list_assistant_approvals_logic,
        ApprovalView, AssistantStatus,
    };
    use crate::commands::{test_state, AppState, CmdError};
    use crate::google::calendar;
    use crate::phone::routes::ROUTES;
    use crate::phone::store;

    const HOST: &str = "pc.tail1234.ts.net";
    const ORIGIN: &str = "https://pc.tail1234.ts.net";

    struct FakeAssets;

    impl Assets for FakeAssets {
        fn get(&self, path: &str) -> Option<(Vec<u8>, String)> {
            match path {
                "phone.html" => Some((b"<!doctype html>".to_vec(), "text/html".into())),
                "manifest.webmanifest" => {
                    Some((b"{}".to_vec(), "application/manifest+json".into()))
                }
                "sw.js" => Some((b"// sw".to_vec(), "application/javascript".into())),
                "phone-assets/app.js" => {
                    Some((b"console.log(1);".to_vec(), "application/javascript".into()))
                }
                _ => None,
            }
        }
    }

    use crate::assistant::remote_model::{
        ModelLine, ModelRequest, ModelView, RemoteModel, WireCall,
    };
    use crate::assistant::router::RouterError;

    struct TestBackend {
        state: Arc<AppState>,
        data_dir: std::path::PathBuf,
        approve_calls: Arc<AtomicUsize>,
    }

    impl Backend for TestBackend {
        fn assistant_status(&self) -> BoxFuture<'static, Result<AssistantStatus, CmdError>> {
            let state = Arc::clone(&self.state);
            Box::pin(async move { assistant_status_logic(&state).await })
        }

        fn latest_brief(
            &self,
        ) -> BoxFuture<'static, Result<Option<assistant_store::BriefRow>, CmdError>> {
            let pool = self.state.pool.clone();
            Box::pin(async move {
                assistant_store::latest_brief(&pool)
                    .await
                    .map_err(|_| CmdError::Internal)
            })
        }

        fn list_attention(&self) -> BoxFuture<'static, Result<Vec<RankedItem>, CmdError>> {
            let state = Arc::clone(&self.state);
            Box::pin(async move {
                crate::assistant::triage::current_ranked(&state, OffsetDateTime::now_utc())
                    .await
                    .map_err(CmdError::Assistant)
            })
        }

        fn label_attention(
            &self,
            item_key: String,
            urgent: bool,
        ) -> BoxFuture<'static, Result<(), CmdError>> {
            let state = Arc::clone(&self.state);
            Box::pin(async move {
                label_attention_logic(&state, &item_key, urgent, OffsetDateTime::now_utc()).await
            })
        }

        fn chat_history(
            &self,
            channel_id: i64,
        ) -> BoxFuture<'static, Result<Vec<assistant_store::MessageRow>, CmdError>> {
            let state = Arc::clone(&self.state);
            Box::pin(async move { assistant_history_logic(&state, channel_id).await })
        }

        fn chat_send(
            &self,
            _channel_id: i64,
            _text: String,
            _on_event: Box<dyn FnMut(ChatEvent) + Send>,
        ) -> BoxFuture<'static, Result<assistant_store::MessageRow, String>> {
            Box::pin(async { Err("The assistant is off.".to_string()) })
        }

        fn chat_cancel(&self) {
            cancel_chat_logic(&self.state);
        }

        fn list_approvals(&self) -> BoxFuture<'static, Result<Vec<ApprovalView>, CmdError>> {
            let state = Arc::clone(&self.state);
            Box::pin(async move { list_assistant_approvals_logic(&state).await })
        }

        fn approve(
            &self,
            id: i64,
            digest: String,
        ) -> BoxFuture<'static, Result<assistant_store::ApprovalRow, String>> {
            let pool = self.state.pool.clone();
            let calls = Arc::clone(&self.approve_calls);
            Box::pin(async move {
                approvals::approve_inner(
                    &pool,
                    id,
                    &digest,
                    OffsetDateTime::now_utc(),
                    |_| true,
                    |_, _| async move {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok("ran".to_string())
                    },
                )
                .await
            })
        }

        fn reject(
            &self,
            id: i64,
        ) -> BoxFuture<'static, Result<assistant_store::ApprovalRow, String>> {
            let pool = self.state.pool.clone();
            Box::pin(async move {
                let now = calendar::format_instant(OffsetDateTime::now_utc());
                approvals::reject_inner(&pool, id, &now).await
            })
        }

        fn list_reminders(
            &self,
        ) -> BoxFuture<'static, Result<Vec<assistant_store::ReminderRow>, CmdError>> {
            let pool = self.state.pool.clone();
            Box::pin(async move {
                assistant_store::list_reminders(&pool)
                    .await
                    .map_err(|_| CmdError::Internal)
            })
        }

        fn complete_reminder(&self, id: i64) -> BoxFuture<'static, Result<bool, CmdError>> {
            let state = Arc::clone(&self.state);
            Box::pin(async move { complete_assistant_reminder_logic(&state, id).await })
        }

        fn news_active(&self) -> bool {
            self.state.module_active(ModuleId::News)
        }

        fn list_news(
            &self,
            topic: Option<String>,
            saved: bool,
            offset: usize,
        ) -> BoxFuture<'static, Result<crate::commands::news::NewsPage, CmdError>> {
            let state = Arc::clone(&self.state);
            Box::pin(async move {
                state.require(ModuleId::News)?;
                crate::commands::news::list_news_logic(
                    &state.pool,
                    topic.as_deref(),
                    saved,
                    offset,
                    None,
                    OffsetDateTime::now_utc(),
                )
                .await
            })
        }

        fn news_image(
            &self,
            article_id: i64,
        ) -> BoxFuture<'static, Result<Option<(Vec<u8>, &'static str)>, CmdError>> {
            let state = Arc::clone(&self.state);
            let dir = self.data_dir.clone();
            Box::pin(async move {
                state.require(ModuleId::News)?;
                Ok(crate::news::image::load(&dir, &state.pool, article_id).await)
            })
        }

        fn set_news_saved(
            &self,
            id: i64,
            saved: bool,
        ) -> BoxFuture<'static, Result<bool, CmdError>> {
            let state = Arc::clone(&self.state);
            Box::pin(async move {
                state.require(ModuleId::News)?;
                crate::news::store::set_saved(&state.pool, id, saved)
                    .await
                    .map_err(|_| CmdError::Internal)
            })
        }

        fn summarise_news(
            &self,
            _id: i64,
        ) -> BoxFuture<'static, Result<crate::news::view::StoryView, String>> {
            Box::pin(async { Err("Another model is loaded: other".to_string()) })
        }

        fn start_news_refresh(&self) -> Result<(), CmdError> {
            self.state.require(ModuleId::News)?;
            Ok(())
        }

        fn model_view(&self) -> BoxFuture<'static, ModelView> {
            Box::pin(async {
                ModelView {
                    model: Some("qwen".to_string()),
                    loaded: true,
                    context: Some(32_000),
                    busy: false,
                    on: true,
                }
            })
        }

        /// A message of "wait" runs until the other computer goes away.
        fn model_chat(
            &self,
            request: ModelRequest,
            keep_going: Arc<dyn Fn() -> bool + Send + Sync>,
            lines: tokio::sync::mpsc::UnboundedSender<ModelLine>,
        ) -> BoxFuture<'static, ()> {
            Box::pin(async move {
                let _ = lines.send(ModelLine::Text {
                    delta: "Hel".to_string(),
                });
                if request.messages[0]["content"] == "wait" {
                    while keep_going() {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    MODEL_STOPPED.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                let _ = lines.send(ModelLine::Text {
                    delta: "lo".to_string(),
                });
                let _ = lines.send(ModelLine::Done {
                    text: "Hello".to_string(),
                    tool_calls: vec![WireCall {
                        id: "c1".to_string(),
                        name: "read_file".to_string(),
                        arguments: "{\"path\":\"a.md\"}".to_string(),
                    }],
                    used: Some(12),
                });
            })
        }
    }

    static MODEL_STOPPED: AtomicUsize = AtomicUsize::new(0);

    struct RawResp {
        status: u16,
        headers: HashMap<String, String>,
        body: String,
    }

    async fn send_raw(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> RawResp {
        let mut sock = TcpStream::connect(addr).await.unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if !body.is_empty() || method != "GET" {
            req.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        req.push_str("Connection: close\r\n\r\n");
        let _ = sock.write_all(req.as_bytes()).await;
        if !body.is_empty() {
            // The server may answer 413 and close before draining an oversized body.
            let _ = sock.write_all(body).await;
        }
        let _ = sock.flush().await;

        let mut buf = Vec::new();
        sock.read_to_end(&mut buf).await.unwrap();
        let end = buf
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP headers in response");
        let head = String::from_utf8_lossy(&buf[..end]);
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap();
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let mut map = HashMap::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let body = String::from_utf8_lossy(&buf[end + 4..]).into_owned();
        RawResp {
            status,
            headers: map,
            body,
        }
    }

    fn concrete_path(path: &str) -> String {
        path.replace("{id}", "1").replace("{file}", "app.js")
    }

    fn assert_security_headers(resp: &RawResp, expect_no_store: bool) {
        assert_eq!(
            resp.headers
                .get("content-security-policy")
                .map(String::as_str),
            Some(guard::CSP_HEADER_VALUE)
        );
        assert_eq!(
            resp.headers
                .get("x-content-type-options")
                .map(String::as_str),
            Some("nosniff")
        );
        assert_eq!(
            resp.headers.get("referrer-policy").map(String::as_str),
            Some("no-referrer")
        );
        if expect_no_store {
            assert_eq!(
                resp.headers.get("cache-control").map(String::as_str),
                Some("no-store")
            );
        }
        assert!(
            resp.headers
                .keys()
                .all(|k| !k.starts_with("access-control-")),
            "unexpected CORS header: {:?}",
            resp.headers
        );
    }

    async fn spawn_test_server() -> (
        tempfile::TempDir,
        Arc<AppState>,
        SocketAddr,
        Arc<AtomicUsize>,
    ) {
        let (dir, raw_state) = test_state(&[ModuleId::Llm]).await;
        let state = Arc::new(raw_state);
        let calls = Arc::new(AtomicUsize::new(0));
        let backend: Arc<dyn Backend> = Arc::new(TestBackend {
            state: Arc::clone(&state),
            data_dir: dir.path().to_path_buf(),
            approve_calls: Arc::clone(&calls),
        });
        let (addr, _events) = state
            .phone
            .start_for_test(
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                HOST.to_string(),
                state.pool.clone(),
                backend,
                Arc::new(FakeAssets),
                None,
                None,
            )
            .await
            .unwrap();
        (dir, state, addr, calls)
    }

    async fn create_session(pool: &SqlitePool, token: &str, at: OffsetDateTime) -> i64 {
        store::create(
            pool,
            &store::hash(token),
            "Phone",
            &calendar::format_instant(at),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn guard_rejects_bad_host_funnel_origin_content_type_and_cookie_on_every_route() {
        let (_d, state, addr, _) = spawn_test_server().await;
        let expired_tok = "expired-token";
        let old = OffsetDateTime::now_utc() - TimeDuration::days(91);
        create_session(&state.pool, expired_tok, old).await;

        for &(method, raw_path) in ROUTES {
            let path = concrete_path(raw_path);
            let is_api = path == "/api" || path.starts_with("/api/");

            // Wrong host -> 421
            let r = send_raw(addr, method, &path, &[("Host", "evil.ts.net")], b"").await;
            assert_eq!(r.status, 421, "wrong host {method} {path}");
            assert_security_headers(&r, is_api);

            // Missing host -> 421
            let r = send_raw(addr, method, &path, &[], b"").await;
            assert_eq!(r.status, 421, "missing host {method} {path}");

            // Two Host headers -> 421
            let r = send_raw(addr, method, &path, &[("Host", HOST), ("Host", HOST)], b"").await;
            assert_eq!(r.status, 421, "two hosts {method} {path}");

            // Funnel header -> 403
            let r = send_raw(
                addr,
                method,
                &path,
                &[("Host", HOST), ("Tailscale-Funnel-Request", "?1")],
                b"",
            )
            .await;
            assert_eq!(r.status, 403, "funnel {method} {path}");

            if method != "GET" {
                // Missing Origin -> 403
                let r = send_raw(
                    addr,
                    method,
                    &path,
                    &[("Host", HOST), ("Content-Type", "application/json")],
                    b"{}",
                )
                .await;
                assert_eq!(r.status, 403, "missing origin {method} {path}");

                // Wrong Origin -> 403
                let r = send_raw(
                    addr,
                    method,
                    &path,
                    &[
                        ("Host", HOST),
                        ("Origin", "https://evil.ts.net"),
                        ("Content-Type", "application/json"),
                    ],
                    b"{}",
                )
                .await;
                assert_eq!(r.status, 403, "wrong origin {method} {path}");

                // Wrong Content-Type -> 415
                let r = send_raw(
                    addr,
                    method,
                    &path,
                    &[
                        ("Host", HOST),
                        ("Origin", ORIGIN),
                        ("Content-Type", "text/plain"),
                    ],
                    b"{}",
                )
                .await;
                assert_eq!(r.status, 415, "wrong ct {method} {path}");
            }

            if is_api && !(method == "POST" && path == "/api/pair") {
                let base_headers: Vec<(&str, &str)> = if method == "GET" {
                    vec![("Host", HOST)]
                } else {
                    vec![
                        ("Host", HOST),
                        ("Origin", ORIGIN),
                        ("Content-Type", "application/json"),
                    ]
                };

                // No cookie -> 401
                let r = send_raw(addr, method, &path, &base_headers, b"").await;
                assert_eq!(r.status, 401, "no cookie {method} {path}");
                assert_security_headers(&r, true);

                // Unknown cookie -> 401
                let mut h = base_headers.clone();
                h.push(("Cookie", "__Host-astryn=unknown"));
                let r = send_raw(addr, method, &path, &h, b"").await;
                assert_eq!(r.status, 401, "unknown cookie {method} {path}");

                // Expired session -> 401
                let mut h = base_headers;
                h.push(("Cookie", "__Host-astryn=expired-token"));
                let r = send_raw(addr, method, &path, &h, b"").await;
                assert_eq!(r.status, 401, "expired cookie {method} {path}");
            }
        }

        state.phone.stop().await;
    }

    #[tokio::test]
    async fn pair_cookie_attributes_and_five_wrong_tries_drop_code() {
        let (_d, state, addr, _) = spawn_test_server().await;
        let code = state.phone.pairing.start(Instant::now()).unwrap();
        let wrong = if code == "00000000" {
            "00000001"
        } else {
            "00000000"
        };
        let headers = [
            ("Host", HOST),
            ("Origin", ORIGIN),
            ("Content-Type", "application/json; charset=utf-8"),
        ];

        for _ in 0..5 {
            let body = json!({ "code": wrong, "name": "Phone" }).to_string();
            let r = send_raw(addr, "POST", "/api/pair", &headers, body.as_bytes()).await;
            assert_eq!(r.status, 403);
            assert_eq!(
                serde_json::from_str::<Value>(&r.body).unwrap(),
                json!({ "error": "Wrong or expired code." })
            );
        }

        // Right code no longer works after 5 wrong tries.
        let body = json!({ "code": code, "name": "Phone" }).to_string();
        let r = send_raw(addr, "POST", "/api/pair", &headers, body.as_bytes()).await;
        assert_eq!(r.status, 403);

        // Fresh code succeeds and sets the exact hardened cookie.
        let fresh = state.phone.pairing.start(Instant::now()).unwrap();
        let body = json!({ "code": fresh, "name": "My Phone" }).to_string();
        let r = send_raw(addr, "POST", "/api/pair", &headers, body.as_bytes()).await;
        assert_eq!(r.status, 200);
        let cookie = r.headers.get("set-cookie").unwrap();
        assert!(cookie.starts_with("__Host-astryn="));
        assert!(cookie.ends_with("; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=7776000"));
        assert_security_headers(&r, true);

        state.phone.stop().await;
    }

    #[tokio::test]
    async fn static_assets_traversal_and_security_headers() {
        let (_d, state, addr, _) = spawn_test_server().await;

        let ok = send_raw(addr, "GET", "/", &[("Host", HOST)], b"").await;
        assert_eq!(ok.status, 200);
        assert_security_headers(&ok, false);

        let sw = send_raw(addr, "GET", "/sw.js", &[("Host", HOST)], b"").await;
        assert_eq!(sw.status, 200);
        assert_eq!(
            sw.headers.get("cache-control").map(String::as_str),
            Some("no-cache")
        );
        assert_security_headers(&sw, false);

        for bad in [
            "/index.html",
            "/phone-assets/../index.html",
            "/phone-assets/%2e%2e/index.html",
            "/assets/x.js",
        ] {
            let r = send_raw(addr, "GET", bad, &[("Host", HOST)], b"").await;
            assert_eq!(r.status, 404, "expected 404 for {bad}");
            assert_security_headers(&r, false);
        }

        state.phone.stop().await;
    }

    #[tokio::test]
    async fn chat_rejects_replace_field_and_bodies_over_64kb() {
        let (_d, state, addr, _) = spawn_test_server().await;
        let tok = "valid-token";
        create_session(&state.pool, tok, OffsetDateTime::now_utc()).await;
        let cookie = format!("__Host-astryn={tok}");
        let headers = [
            ("Host", HOST),
            ("Origin", ORIGIN),
            ("Content-Type", "application/json"),
            ("Cookie", cookie.as_str()),
        ];

        let r = send_raw(
            addr,
            "POST",
            "/api/chat",
            &headers,
            br#"{"text":"hi","replace":true}"#,
        )
        .await;
        assert_eq!(r.status, 400);
        assert_security_headers(&r, true);

        let big = json!({ "text": "a".repeat(guard::MAX_BODY_BYTES + 1024) }).to_string();
        let r = send_raw(addr, "POST", "/api/chat", &headers, big.as_bytes()).await;
        assert_eq!(r.status, 413);
        assert_security_headers(&r, true);

        state.phone.stop().await;
    }

    #[tokio::test]
    async fn approval_with_wrong_digest_returns_409_and_runs_nothing() {
        let (_d, state, addr, calls) = spawn_test_server().await;
        let tok = "valid-token";
        create_session(&state.pool, tok, OffsetDateTime::now_utc()).await;
        let (id, _) = approvals::propose(
            &state.pool,
            "delete_local_task",
            &json!({ "id": "t1" }),
            &calendar::format_instant(OffsetDateTime::now_utc()),
        )
        .await
        .unwrap();

        let cookie = format!("__Host-astryn={tok}");
        let headers = [
            ("Host", HOST),
            ("Origin", ORIGIN),
            ("Content-Type", "application/json"),
            ("Cookie", cookie.as_str()),
        ];
        let body = json!({ "decision": "approve", "digest": "wrong" }).to_string();
        let r = send_raw(
            addr,
            "POST",
            &format!("/api/approvals/{id}"),
            &headers,
            body.as_bytes(),
        )
        .await;
        assert_eq!(r.status, 409);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            assistant_store::get_approval(&state.pool, id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "pending"
        );

        state.phone.stop().await;
    }

    #[tokio::test]
    async fn approval_finishes_when_the_phone_disconnects() {
        let (_d, state, addr, calls) = spawn_test_server().await;
        create_session(&state.pool, "tok", OffsetDateTime::now_utc()).await;
        let payload = json!({ "id": "t1" });
        let now = calendar::format_instant(OffsetDateTime::now_utc());
        let (id, _) = approvals::propose(&state.pool, "delete_local_task", &payload, &now)
            .await
            .unwrap();
        let row = assistant_store::get_approval(&state.pool, id)
            .await
            .unwrap()
            .unwrap();
        let digest = approvals::digest(&row.kind, &row.payload);
        let body = json!({ "decision": "approve", "digest": digest }).to_string();
        let req = format!(
            "POST /api/approvals/{id} HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {ORIGIN}\r\nContent-Type: application/json\r\nCookie: __Host-astryn=tok\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut sock = TcpStream::connect(addr).await.unwrap();
        sock.write_all(req.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(sock);

        for _ in 0..100 {
            let row = assistant_store::get_approval(&state.pool, id)
                .await
                .unwrap()
                .unwrap();
            if row.status == "done" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let row = assistant_store::get_approval(&state.pool, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.status, "done");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        state.phone.stop().await;
    }

    #[tokio::test]
    async fn removing_session_ends_open_stream_and_stop_closes_port() {
        let (_d, state, addr, _) = spawn_test_server().await;
        let tok = "stream-token";
        let sid = create_session(&state.pool, tok, OffsetDateTime::now_utc()).await;

        let mut sock = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET /api/events HTTP/1.1\r\nHost: {HOST}\r\nCookie: __Host-astryn={tok}\r\nConnection: close\r\n\r\n"
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        sock.flush().await.unwrap();

        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let n = tokio::time::timeout(Duration::from_secs(2), sock.read(&mut byte))
                .await
                .unwrap()
                .unwrap();
            assert!(n > 0);
            head.push(byte[0]);
        }
        let head_str = String::from_utf8_lossy(&head);
        assert!(head_str.starts_with("HTTP/1.1 200 OK"));
        assert!(head_str.to_ascii_lowercase().contains("text/event-stream"));

        assert!(store::remove(&state.pool, sid).await.unwrap());

        let mut rest = Vec::new();
        let n = tokio::time::timeout(Duration::from_secs(2), sock.read_to_end(&mut rest))
            .await
            .expect("stream should close promptly after session removal")
            .unwrap();
        // Chunked terminator ("0\r\n\r\n") or immediate close.
        assert!(n == 0 || rest == b"0\r\n\r\n", "unexpected tail: {rest:?}");

        state.phone.stop().await;
        assert!(TcpStream::connect(addr).await.is_err());
    }

    #[tokio::test]
    async fn channels_round_trip_and_chat_validation() {
        let (_d, raw_state) = test_state(&[ModuleId::Llm]).await;
        let state = Arc::new(raw_state);
        let calls = Arc::new(AtomicUsize::new(0));
        let backend: Arc<dyn Backend> = Arc::new(TestBackend {
            state: Arc::clone(&state),
            data_dir: _d.path().to_path_buf(),
            approve_calls: calls,
        });
        let (addr, events) = state
            .phone
            .start_for_test(
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                HOST.to_string(),
                state.pool.clone(),
                backend,
                Arc::new(FakeAssets),
                None,
                None,
            )
            .await
            .unwrap();

        let tok = "channels-token";
        create_session(&state.pool, tok, OffsetDateTime::now_utc()).await;
        let cookie = format!("__Host-astryn={tok}");
        let get_headers = [("Host", HOST), ("Cookie", cookie.as_str())];
        let write_headers = [
            ("Host", HOST),
            ("Origin", ORIGIN),
            ("Content-Type", "application/json"),
            ("Cookie", cookie.as_str()),
        ];

        // List starts with Main.
        let r = send_raw(addr, "GET", "/api/channels", &get_headers, b"").await;
        assert_eq!(r.status, 200);
        let list: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["id"], json!(1));
        assert_eq!(list[0]["name"], json!("Main"));

        // Create -> duplicate error -> update -> read.
        let body = json!({ "name": "Ops", "purpose": "Track alerts." }).to_string();
        let r = send_raw(
            addr,
            "POST",
            "/api/channels",
            &write_headers,
            body.as_bytes(),
        )
        .await;
        assert_eq!(r.status, 200);
        let created: Value = serde_json::from_str(&r.body).unwrap();
        let ch_id = created["id"].as_i64().unwrap();
        assert_eq!(created["name"], json!("Ops"));
        assert_eq!(created["purpose"], json!("Track alerts."));

        let dup = send_raw(
            addr,
            "POST",
            "/api/channels",
            &write_headers,
            body.as_bytes(),
        )
        .await;
        assert_eq!(dup.status, 400);
        assert_eq!(
            serde_json::from_str::<Value>(&dup.body).unwrap(),
            json!({ "error": "A channel with this name already exists." })
        );

        let upd = json!({ "name": "Operations", "purpose": "On-call." }).to_string();
        let r = send_raw(
            addr,
            "POST",
            &format!("/api/channels/{ch_id}"),
            &write_headers,
            upd.as_bytes(),
        )
        .await;
        assert_eq!(r.status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&r.body).unwrap()["name"],
            json!("Operations")
        );

        let r = send_raw(
            addr,
            "POST",
            &format!("/api/channels/{ch_id}/read"),
            &write_headers,
            b"{}",
        )
        .await;
        assert_eq!(r.status, 200);

        // Bad query and unknown channel on GET /api/chat and POST /api/chat.
        for bad_q in [
            "/api/chat?channel=0",
            "/api/chat?channel=-2",
            "/api/chat?channel=nope",
        ] {
            let r = send_raw(addr, "GET", bad_q, &get_headers, b"").await;
            assert_eq!(r.status, 400, "{bad_q}");
            assert_eq!(
                serde_json::from_str::<Value>(&r.body).unwrap(),
                json!({ "error": "Invalid request." })
            );
        }
        let r = send_raw(addr, "GET", "/api/chat?channel=999", &get_headers, b"").await;
        assert_eq!(r.status, 404);
        assert_eq!(
            serde_json::from_str::<Value>(&r.body).unwrap(),
            json!({ "error": "This channel no longer exists." })
        );

        // Even while chat is busy, POST /api/chat checks channel existence first (404, not 409).
        let _busy = events.try_start_chat().unwrap();
        let missing = json!({ "text": "hi", "channelId": 999 }).to_string();
        let r = send_raw(
            addr,
            "POST",
            "/api/chat",
            &write_headers,
            missing.as_bytes(),
        )
        .await;
        assert_eq!(r.status, 404);
        assert_eq!(
            serde_json::from_str::<Value>(&r.body).unwrap(),
            json!({ "error": "This channel no longer exists." })
        );
        drop(_busy);

        // Deleting Main is refused; deleting the created channel succeeds once.
        let r = send_raw(addr, "DELETE", "/api/channels/1", &write_headers, b"{}").await;
        assert_eq!(r.status, 400);
        assert_eq!(
            serde_json::from_str::<Value>(&r.body).unwrap(),
            json!({ "error": "Main can't be renamed or deleted." })
        );

        let r = send_raw(
            addr,
            "DELETE",
            &format!("/api/channels/{ch_id}"),
            &write_headers,
            b"{}",
        )
        .await;
        assert_eq!(r.status, 200);
        let r = send_raw(
            addr,
            "DELETE",
            &format!("/api/channels/{ch_id}"),
            &write_headers,
            b"{}",
        )
        .await;
        assert_eq!(r.status, 404);
        assert_eq!(
            serde_json::from_str::<Value>(&r.body).unwrap(),
            json!({ "error": "This channel no longer exists." })
        );

        state.phone.stop().await;
    }

    #[tokio::test]
    async fn news_routes_respect_module_off_list_image_headers_save_and_summary_error() {
        use crate::news::outlets::Topic;
        use crate::news::store::{self as news_store, NewArticle};

        // 1. News module off: every news route returns 404 with NEWS_OFF_MSG, and /api/state has news: false.
        let (dir_off, raw_off) = test_state(&[ModuleId::Llm]).await;
        let state_off = Arc::new(raw_off);
        let backend_off: Arc<dyn Backend> = Arc::new(TestBackend {
            state: Arc::clone(&state_off),
            data_dir: dir_off.path().to_path_buf(),
            approve_calls: Arc::new(AtomicUsize::new(0)),
        });
        let (addr_off, _) = state_off
            .phone
            .start_for_test(
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                HOST.to_string(),
                state_off.pool.clone(),
                backend_off,
                Arc::new(FakeAssets),
                None,
                None,
            )
            .await
            .unwrap();
        let tok = "news-token";
        create_session(&state_off.pool, tok, OffsetDateTime::now_utc()).await;
        let cookie = format!("__Host-astryn={tok}");
        let get_headers = [("Host", HOST), ("Cookie", cookie.as_str())];
        let write_headers = [
            ("Host", HOST),
            ("Origin", ORIGIN),
            ("Content-Type", "application/json"),
            ("Cookie", cookie.as_str()),
        ];

        let st = send_raw(addr_off, "GET", "/api/state", &get_headers, b"").await;
        assert_eq!(st.status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&st.body).unwrap()["news"],
            false
        );

        for (method, path, body) in [
            ("GET", "/api/news", b"".as_slice()),
            ("GET", "/api/news/image/1", b"".as_slice()),
            ("POST", "/api/news/1/save", br#"{"saved":true}"#.as_slice()),
            ("POST", "/api/news/1/summary", b"{}".as_slice()),
            ("POST", "/api/news/refresh", b"{}".as_slice()),
        ] {
            let h = if method == "GET" {
                get_headers.as_slice()
            } else {
                write_headers.as_slice()
            };
            let r = send_raw(addr_off, method, path, h, body).await;
            assert_eq!(r.status, 404, "{method} {path}");
            assert_eq!(
                serde_json::from_str::<Value>(&r.body).unwrap(),
                json!({ "error": "News is turned off on your PC." })
            );
        }
        state_off.phone.stop().await;

        // 2. News module on.
        let (dir, raw) = test_state(&[ModuleId::Llm, ModuleId::News]).await;
        let state = Arc::new(raw);
        let backend: Arc<dyn Backend> = Arc::new(TestBackend {
            state: Arc::clone(&state),
            data_dir: dir.path().to_path_buf(),
            approve_calls: Arc::new(AtomicUsize::new(0)),
        });
        let (addr, _) = state
            .phone
            .start_for_test(
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                HOST.to_string(),
                state.pool.clone(),
                backend,
                Arc::new(FakeAssets),
                None,
                None,
            )
            .await
            .unwrap();
        create_session(&state.pool, tok, OffsetDateTime::now_utc()).await;
        let now = OffsetDateTime::now_utc();
        news_store::insert_articles(
            &state.pool,
            &[NewArticle {
                outlet: "bbc".into(),
                topic: Topic::World,
                title: "Headline".into(),
                summary: "Body".into(),
                url: "https://bbc/1".into(),
                image_url: None,
                published_ms: news_store::ms(now),
            }],
            now,
        )
        .await
        .unwrap();
        let art_id: i64 = sqlx::query_scalar("SELECT id FROM news_articles")
            .fetch_one(&state.pool)
            .await
            .unwrap();
        let img_dir = crate::news::image::cache_dir(dir.path());
        std::fs::create_dir_all(&img_dir).unwrap();
        std::fs::write(img_dir.join(art_id.to_string()), b"\x89PNG\r\n\x1a\n").unwrap();

        let st = send_raw(addr, "GET", "/api/state", &get_headers, b"").await;
        assert_eq!(st.status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&st.body).unwrap()["news"],
            true
        );

        // List
        let r = send_raw(
            addr,
            "GET",
            "/api/news?topic=&saved=&offset=",
            &get_headers,
            b"",
        )
        .await;
        assert_eq!(r.status, 200);
        let page: Value = serde_json::from_str(&r.body).unwrap();
        let story_id = page["stories"][0]["id"].as_i64().unwrap();
        assert_eq!(page["more"], false);

        // Image hit keeps private max-age header and nosniff
        let img = send_raw(
            addr,
            "GET",
            &format!("/api/news/image/{art_id}"),
            &get_headers,
            b"",
        )
        .await;
        assert_eq!(img.status, 200);
        assert_eq!(
            img.headers.get("content-type").map(String::as_str),
            Some("image/png")
        );
        assert_eq!(
            img.headers
                .get("x-content-type-options")
                .map(String::as_str),
            Some("nosniff")
        );
        assert_eq!(
            img.headers.get("cache-control").map(String::as_str),
            Some("private, max-age=86400")
        );

        // Image miss returns 404 with no-store
        let miss = send_raw(addr, "GET", "/api/news/image/999999", &get_headers, b"").await;
        assert_eq!(miss.status, 404);
        assert_eq!(
            miss.headers.get("cache-control").map(String::as_str),
            Some("no-store")
        );

        // Save
        let save_body = json!({ "saved": true }).to_string();
        let saved = send_raw(
            addr,
            "POST",
            &format!("/api/news/{story_id}/save"),
            &write_headers,
            save_body.as_bytes(),
        )
        .await;
        assert_eq!(saved.status, 200);
        assert!(
            news_store::get(&state.pool, story_id)
                .await
                .unwrap()
                .unwrap()
                .saved
        );

        // Summary error maps to 409 without leaking model name
        let sum = send_raw(
            addr,
            "POST",
            &format!("/api/news/{story_id}/summary"),
            &write_headers,
            b"{}",
        )
        .await;
        assert_eq!(sum.status, 409);
        assert_eq!(
            serde_json::from_str::<Value>(&sum.body).unwrap(),
            json!({ "error": "Another model is loaded on your PC." })
        );

        // Refresh starts in background and returns { started: true }
        let ref_r = send_raw(addr, "POST", "/api/news/refresh", &write_headers, b"{}").await;
        assert_eq!(ref_r.status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&ref_r.body).unwrap(),
            json!({ "started": true })
        );

        state.phone.stop().await;
    }

    fn model_request(content: String) -> ModelRequest {
        ModelRequest {
            messages: vec![serde_json::json!({ "role": "user", "content": content })],
            tools: Vec::new(),
            require_tool: false,
        }
    }

    fn test_base(addr: SocketAddr) -> reqwest::Url {
        reqwest::Url::parse(&format!("http://{addr}/")).unwrap()
    }

    #[tokio::test]
    async fn another_computer_pairs_and_streams_the_model_with_tool_calls_whole() {
        let (_d, state, addr, _) = spawn_test_server().await;

        let code = state.phone.pairing.start(Instant::now()).unwrap();
        let wrong = if code == "00000000" {
            "11111111"
        } else {
            "00000000"
        };
        assert_eq!(
            RemoteModel::pair_for_test(test_base(addr), HOST, wrong).await,
            Err("Wrong or expired code.".to_string())
        );
        let token = RemoteModel::pair_for_test(test_base(addr), HOST, &code)
            .await
            .unwrap();

        let model = RemoteModel::at(test_base(addr), HOST, token);
        assert_eq!(model.info().await.unwrap().context, Some(32_000));

        let mut words = String::new();
        let reply = model
            .complete(
                // Over the 64 KB every other route allows.
                &model_request("x".repeat(100_000)),
                Duration::from_secs(10),
                &|| true,
                &mut |event| {
                    if let ChatEvent::Text { delta } = event {
                        words.push_str(&delta);
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(words, "Hello");
        assert_eq!(reply.used, Some(12));
        assert_eq!(reply.tool_calls.len(), 1);
        assert_eq!(reply.tool_calls[0].name, "read_file");
        assert_eq!(reply.tool_calls[0].arguments, "{\"path\":\"a.md\"}");
    }

    #[tokio::test]
    async fn the_model_routes_need_a_session_and_cap_the_body_at_2_mb() {
        let (_d, state, addr, _) = spawn_test_server().await;
        let stranger = RemoteModel::at(test_base(addr), HOST, "not-a-session".to_string());
        assert_eq!(stranger.info().await, Err(RouterError::PairAgain));

        let token = "session-token";
        create_session(&state.pool, token, OffsetDateTime::now_utc()).await;
        let cookie = format!("__Host-astryn={token}");
        let origin = format!("https://{HOST}");
        let headers = [
            ("Host", HOST),
            ("Origin", origin.as_str()),
            ("Content-Type", "application/json"),
            ("Cookie", cookie.as_str()),
        ];
        let body = serde_json::to_vec(&model_request("x".repeat(2 * 1024 * 1024))).unwrap();
        let r = send_raw(addr, "POST", "/api/model/chat", &headers, &body).await;
        assert_eq!(r.status, 413);

        let r = send_raw(
            addr,
            "POST",
            "/api/model/chat",
            &headers,
            br#"{"messages":[]}"#,
        )
        .await;
        assert_eq!(r.status, 400);
    }

    #[tokio::test]
    async fn the_model_stops_when_the_other_computer_goes_away() {
        let (_d, state, addr, _) = spawn_test_server().await;
        let token = "session-token";
        create_session(&state.pool, token, OffsetDateTime::now_utc()).await;
        let model = RemoteModel::at(test_base(addr), HOST, token.to_string());
        let before = MODEL_STOPPED.load(Ordering::SeqCst);

        let stopped = std::sync::atomic::AtomicBool::new(false);
        let got = model
            .complete(
                &model_request("wait".to_string()),
                Duration::from_secs(10),
                &|| !stopped.load(Ordering::SeqCst),
                &mut |_| stopped.store(true, Ordering::SeqCst),
            )
            .await;
        assert_eq!(got, Err(RouterError::Canceled));

        // Noticed at the latest with the next blank line.
        for _ in 0..600 {
            if MODEL_STOPPED.load(Ordering::SeqCst) > before {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the model kept running");
    }
}
