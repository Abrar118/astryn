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

    vec![approvals_id, brief_id]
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

    struct TestBackend {
        state: Arc<AppState>,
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
            _on_text: Box<dyn FnMut(&str) + Send>,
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
    }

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
}
