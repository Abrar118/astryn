//! Phone Server-Sent Events hub, per-session stream limits, chat busy guard,
//! session removal signals, and wake-up push dispatch.

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use axum::response::sse::Event;
use futures_util::stream::{self, Stream};
use serde_json::json;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tokio::sync::{broadcast, watch};

use super::{push, store};
use crate::assistant::router::ChatEvent;

pub const MAX_STREAMS_PER_SESSION: usize = 4;
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(25);
const BROADCAST_CAPACITY: usize = 256;
const GONE_CAPACITY: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhoneEvent {
    ChatText {
        channel_id: i64,
        delta: String,
    },
    /// Everything but the answer's text: thinking, tool calls, context use.
    ChatActivity {
        channel_id: i64,
        event: ChatEvent,
    },
    ChatDone {
        channel_id: i64,
    },
    ChatError {
        channel_id: i64,
        error: String,
    },
    Approvals,
    Brief,
    News,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionGone {
    One(i64),
    All,
}

type Registry = Mutex<Vec<(PathBuf, Weak<broadcast::Sender<SessionGone>>)>>;

fn registry() -> &'static Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(Vec::new()))
}

/// Ends open streams belonging to `session_id` on any live hub backed by `pool`.
pub fn notify_session_removed(pool: &SqlitePool, session_id: i64) {
    notify_pool(pool, SessionGone::One(session_id));
}

/// Ends all open streams on any live hub backed by `pool`.
pub fn notify_all_sessions_removed(pool: &SqlitePool) {
    notify_pool(pool, SessionGone::All);
}

fn notify_pool(pool: &SqlitePool, msg: SessionGone) {
    let key = pool.connect_options().get_filename().to_path_buf();
    let mut guard = registry().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(path, weak)| {
        if let Some(tx) = weak.upgrade() {
            if *path == key {
                let _ = tx.send(msg);
            }
            true
        } else {
            false
        }
    });
}

pub struct Events {
    tx: broadcast::Sender<PhoneEvent>,
    gone: Arc<broadcast::Sender<SessionGone>>,
    streams: Mutex<HashMap<i64, usize>>,
    chat_busy: AtomicBool,
    last_pending_approval_id: AtomicI64,
}

pub struct StreamGuard {
    events: Arc<Events>,
    session_id: i64,
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.events.release_stream(self.session_id);
    }
}

pub struct BusyGuard {
    events: Arc<Events>,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.events.chat_busy.store(false, Ordering::SeqCst);
    }
}

struct SseState {
    rx: broadcast::Receiver<PhoneEvent>,
    gone_rx: broadcast::Receiver<SessionGone>,
    shutdown_rx: watch::Receiver<bool>,
    keepalive: tokio::time::Interval,
    pool: SqlitePool,
    session_id: i64,
    _guard: StreamGuard,
}

/// Waits until the server is told to stop.
pub async fn stopped(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|&stopped| stopped).await;
}

fn to_sse_event(ev: PhoneEvent) -> Event {
    match ev {
        PhoneEvent::ChatText { channel_id, delta } => Event::default()
            .event("chat-text")
            .data(json!({ "channelId": channel_id, "delta": delta }).to_string()),
        PhoneEvent::ChatActivity { channel_id, event } => Event::default()
            .event("chat-activity")
            .data(json!({ "channelId": channel_id, "event": event }).to_string()),
        PhoneEvent::ChatDone { channel_id } => Event::default()
            .event("chat-done")
            .data(json!({ "channelId": channel_id }).to_string()),
        PhoneEvent::ChatError { channel_id, error } => Event::default()
            .event("chat-error")
            .data(json!({ "channelId": channel_id, "error": error }).to_string()),
        PhoneEvent::Approvals => Event::default().event("approvals").data("{}"),
        PhoneEvent::Brief => Event::default().event("brief").data("{}"),
        PhoneEvent::News => Event::default().event("news").data("{}"),
    }
}

async fn max_pending_approval_id(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar::<_, Option<i64>>(
        "SELECT MAX(id) FROM assistant_approvals WHERE status = 'pending'",
    )
    .fetch_one(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(0)
}

impl Events {
    /// Creates an event hub registered to receive session-removal signals for `pool`.
    pub fn new_for_pool(pool: &SqlitePool) -> Arc<Self> {
        let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let (gone_tx, _) = broadcast::channel(GONE_CAPACITY);
        let gone = Arc::new(gone_tx);
        let path = pool.connect_options().get_filename().to_path_buf();
        {
            let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
            reg.retain(|(_, weak)| weak.strong_count() > 0);
            reg.push((path, Arc::downgrade(&gone)));
        }
        Arc::new(Self {
            tx,
            gone,
            streams: Mutex::new(HashMap::new()),
            chat_busy: AtomicBool::new(false),
            last_pending_approval_id: AtomicI64::new(0),
        })
    }

    pub fn send(&self, event: PhoneEvent) {
        let _ = self.tx.send(event);
    }

    /// For a stream that has to end when its pairing is removed.
    pub fn watch_gone(&self) -> broadcast::Receiver<SessionGone> {
        self.gone.subscribe()
    }

    pub fn end_session(&self, session_id: i64) {
        let _ = self.gone.send(SessionGone::One(session_id));
    }

    pub fn end_all(&self) {
        let _ = self.gone.send(SessionGone::All);
    }

    pub fn try_open_stream(self: &Arc<Self>, session_id: i64) -> Option<StreamGuard> {
        let mut map = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        let count = map.entry(session_id).or_insert(0);
        if *count >= MAX_STREAMS_PER_SESSION {
            return None;
        }
        *count += 1;
        Some(StreamGuard {
            events: Arc::clone(self),
            session_id,
        })
    }

    fn release_stream(&self, session_id: i64) {
        let mut map = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = map.get_mut(&session_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                map.remove(&session_id);
            }
        }
    }

    pub fn has_open_stream(&self, session_id: i64) -> bool {
        let map = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        map.get(&session_id).copied().unwrap_or(0) > 0
    }

    pub fn try_start_chat(self: &Arc<Self>) -> Option<BusyGuard> {
        self.chat_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| BusyGuard {
                events: Arc::clone(self),
            })
    }

    pub fn is_chat_busy(&self) -> bool {
        self.chat_busy.load(Ordering::SeqCst)
    }

    /// Initializes the approval watermark so pre-existing rows never trigger a push later.
    pub async fn seed_pending_approval_id(&self, pool: &SqlitePool) {
        let current = max_pending_approval_id(pool).await;
        self.last_pending_approval_id
            .fetch_max(current, Ordering::SeqCst);
    }

    /// Emits `approvals` on the stream; sends pushes only when the highest pending id grew.
    pub async fn handle_approvals_changed(
        &self,
        pool: &SqlitePool,
        pusher: Option<&push::Pusher>,
        vapid: Option<&push::Vapid>,
        now: Instant,
    ) -> bool {
        self.send(PhoneEvent::Approvals);
        let current = max_pending_approval_id(pool).await;
        let prev = self
            .last_pending_approval_id
            .fetch_max(current, Ordering::SeqCst);
        if current > prev {
            if let (Some(pusher), Some(vapid)) = (pusher, vapid) {
                self.send_pushes(pool, pusher, vapid, now).await;
            }
            true
        } else {
            false
        }
    }

    /// Sends a wake-up push to every stored subscription whose session has no open stream.
    /// Deletes any subscription reported as `Sent::Gone`.
    pub async fn send_pushes(
        &self,
        pool: &SqlitePool,
        pusher: &push::Pusher,
        vapid: &push::Vapid,
        now: Instant,
    ) {
        let Ok(subs) = store::list_push(pool).await else {
            return;
        };
        for (session_id, endpoint) in subs {
            if self.has_open_stream(session_id) {
                continue;
            }
            if pusher.send(vapid, session_id, &endpoint, now).await == push::Sent::Gone {
                let _ = store::clear_push_endpoint(pool, &endpoint).await;
            }
        }
    }

    pub fn stream(
        self: &Arc<Self>,
        pool: SqlitePool,
        session_id: i64,
        shutdown_rx: watch::Receiver<bool>,
        guard: StreamGuard,
    ) -> impl Stream<Item = Result<Event, Infallible>> + Send + 'static {
        let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        keepalive.reset();
        let state = SseState {
            rx: self.tx.subscribe(),
            gone_rx: self.gone.subscribe(),
            shutdown_rx,
            keepalive,
            pool,
            session_id,
            _guard: guard,
        };
        stream::unfold(state, |mut st| async move {
            if *st.shutdown_rx.borrow() {
                return None;
            }
            loop {
                tokio::select! {
                    biased;
                    _ = stopped(&mut st.shutdown_rx) => {
                        return None;
                    }
                    gone = st.gone_rx.recv() => {
                        match gone {
                            Ok(SessionGone::All) => return None,
                            Ok(SessionGone::One(id)) if id == st.session_id => return None,
                            Ok(SessionGone::One(_)) => continue,
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                if !store::session_active(
                                    &st.pool,
                                    st.session_id,
                                    OffsetDateTime::now_utc(),
                                )
                                .await
                                {
                                    return None;
                                }
                                continue;
                            }
                            Err(broadcast::error::RecvError::Closed) => return None,
                        }
                    }
                    msg = st.rx.recv() => {
                        match msg {
                            Ok(ev) => return Some((Ok(to_sse_event(ev)), st)),
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                return Some((Ok(Event::default().event("resync").data("{}")), st));
                            }
                            Err(broadcast::error::RecvError::Closed) => return None,
                        }
                    }
                    _ = st.keepalive.tick() => {
                        if !store::session_active(
                            &st.pool,
                            st.session_id,
                            OffsetDateTime::now_utc(),
                        )
                        .await
                        {
                            return None;
                        }
                        return Some((Ok(Event::default().comment("keep-alive")), st));
                    }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::store as assistant_store;

    async fn temp_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    #[tokio::test]
    async fn busy_guard_resets_on_drop_and_panic() {
        let (_d, pool) = temp_pool().await;
        let events = Events::new_for_pool(&pool);
        assert!(!events.is_chat_busy());

        let g = events.try_start_chat().unwrap();
        assert!(events.is_chat_busy());
        assert!(events.try_start_chat().is_none());
        drop(g);
        assert!(!events.is_chat_busy());

        let e2 = Arc::clone(&events);
        let res = std::panic::catch_unwind(move || {
            let _g = e2.try_start_chat().unwrap();
            panic!("boom");
        });
        assert!(res.is_err());
        assert!(!events.is_chat_busy());
    }

    #[tokio::test]
    async fn enforces_four_streams_per_session() {
        let (_d, pool) = temp_pool().await;
        let events = Events::new_for_pool(&pool);
        assert!(!events.has_open_stream(1));

        let g1 = events.try_open_stream(1).unwrap();
        let _g2 = events.try_open_stream(1).unwrap();
        let _g3 = events.try_open_stream(1).unwrap();
        let _g4 = events.try_open_stream(1).unwrap();
        assert!(events.try_open_stream(1).is_none());
        assert!(events.has_open_stream(1));
        assert!(events.try_open_stream(2).is_some());

        drop(g1);
        assert!(events.try_open_stream(1).is_some());
    }

    #[tokio::test]
    async fn approvals_push_only_when_highest_pending_id_grows() {
        let (_d, pool) = temp_pool().await;
        let events = Events::new_for_pool(&pool);
        let now = Instant::now();

        let id1 = assistant_store::add_approval(&pool, "k", "{}", "s1", "2026-12-30T10:00:00Z")
            .await
            .unwrap();
        events.seed_pending_approval_id(&pool).await;
        assert!(
            !events
                .handle_approvals_changed(&pool, None, None, now)
                .await
        );

        let id2 = assistant_store::add_approval(&pool, "k", "{}", "s2", "2026-12-30T10:01:00Z")
            .await
            .unwrap();
        assert!(id2 > id1);
        assert!(
            events
                .handle_approvals_changed(&pool, None, None, now)
                .await
        );
        // Same highest id does not push again.
        assert!(
            !events
                .handle_approvals_changed(&pool, None, None, now)
                .await
        );

        // Deciding the newest approval lowers max pending id; must not push.
        assistant_store::reject_approval(&pool, id2, "2026-12-30T10:02:00Z")
            .await
            .unwrap();
        assert!(
            !events
                .handle_approvals_changed(&pool, None, None, now)
                .await
        );

        // A newer approval pushes again.
        assistant_store::add_approval(&pool, "k", "{}", "s3", "2026-12-30T10:03:00Z")
            .await
            .unwrap();
        assert!(
            events
                .handle_approvals_changed(&pool, None, None, now)
                .await
        );
    }

    #[tokio::test]
    async fn lagged_receiver_emits_resync_event() {
        let (_d, pool) = temp_pool().await;
        let sid = store::create(&pool, &store::hash("tok"), "Phone", "2026-12-30T10:00:00Z")
            .await
            .unwrap();
        let events = Events::new_for_pool(&pool);
        let (_tx, rx) = watch::channel(false);
        let guard = events.try_open_stream(sid).unwrap();
        let mut s = Box::pin(events.stream(pool.clone(), sid, rx, guard));

        for i in 0..(BROADCAST_CAPACITY + 10) {
            events.send(PhoneEvent::ChatText {
                channel_id: 1,
                delta: i.to_string(),
            });
        }

        let item = futures_util::StreamExt::next(&mut s)
            .await
            .unwrap()
            .unwrap();
        let debug = format!("{item:?}");
        assert!(
            debug.contains("resync"),
            "expected resync event, got {debug}"
        );
    }

    #[test]
    fn chat_events_include_channel_id() {
        let text = format!(
            "{:?}",
            to_sse_event(PhoneEvent::ChatText {
                channel_id: 2,
                delta: "hi".to_string(),
            })
        );
        assert!(text.contains("chat-text"));
        assert!(text.contains("channelId"));
        assert!(text.contains(":2"));
        assert!(text.contains("hi"));

        let activity = format!(
            "{:?}",
            to_sse_event(PhoneEvent::ChatActivity {
                channel_id: 2,
                event: ChatEvent::Tool {
                    id: "c1".to_string(),
                    name: "search_mail".to_string(),
                    args: "{}".to_string(),
                },
            })
        )
        .replace('\\', "");
        assert!(activity.contains("chat-activity"));
        assert!(activity.contains(r#""channelId":2"#));
        assert!(activity.contains(r#""type":"tool""#));
        assert!(activity.contains(r#""name":"search_mail""#));

        let done = format!("{:?}", to_sse_event(PhoneEvent::ChatDone { channel_id: 3 }));
        assert!(done.contains("chat-done"));
        assert!(done.contains(r#"{\"channelId\":3}"#) || done.contains(r#"{"channelId":3}"#));

        let err = format!(
            "{:?}",
            to_sse_event(PhoneEvent::ChatError {
                channel_id: 4,
                error: "bad".to_string(),
            })
        );
        assert!(err.contains("chat-error"));
        assert!(err.contains("channelId"));
        assert!(err.contains(":4"));
    }
}
