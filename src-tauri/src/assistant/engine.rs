//! Lifecycle, settings, and model ownership for the local assistant.
//! Astryn only ever unloads a model that it loaded itself.

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use super::router::{LoadTiming, ModelState, Router, RouterError};
use crate::commands::reports::get_llm_config_logic;
use crate::commands::{AppState, LLM_API_KEY_ACCOUNT};
use crate::db;
use crate::modules::ModuleId;

const ENABLED_KEY: &str = "assistant_enabled";
const BRIEF_TIMES_KEY: &str = "assistant_brief_times";
const IDLE_MINUTES_KEY: &str = "assistant_idle_minutes";
const CALENDAR_WRITE_KEY: &str = "assistant_calendar_write";
const GMAIL_WRITE_KEY: &str = "assistant_gmail_write";
const CHAT_WRITE_KEY: &str = "assistant_chat_write";
const CHECK_MINUTES_KEY: &str = "assistant_check_minutes";
const MAX_BRIEF_TIMES: usize = 4;
const MIN_IDLE_MINUTES: u32 = 1;
const MAX_IDLE_MINUTES: u32 = 120;
const VALID_CHECK_MINUTES: [u32; 4] = [0, 15, 30, 60];
pub(crate) const OFF_MSG: &str = "The assistant is off.";
pub(crate) const BUSY_MSG: &str = "Busy.";
pub(crate) const DESKTOP_MSG: &str = "The desktop does this. This computer only uses its chat.";

#[derive(Default)]
pub struct AssistantState {
    pub(super) busy: tokio::sync::Mutex<()>,
    /// Chat answers queued or running.
    chats: AtomicUsize,
    /// A job holds the model and listens to `interrupt`.
    working: AtomicBool,
    interrupt: tokio::sync::Notify,
    loaded: std::sync::Mutex<Option<Loaded>>,
    /// Bumped when the assistant is turned off: stops everything.
    pub generation: AtomicU64,
    /// Bumped by the chat's Stop button: stops only the chat.
    pub chat_generation: AtomicU64,
}

struct Loaded {
    /// Where it was loaded, so it can still be unloaded after the settings change.
    router: Router,
    model: String,
    last_used: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub brief_times: Vec<String>,
    pub idle_minutes: u32,
    #[serde(default)]
    pub calendar_write: bool,
    #[serde(default)]
    pub gmail_write: bool,
    #[serde(default)]
    pub chat_write: bool,
    /// Interval in minutes for checking new mail/chat with the model (0, 15, 30, or 60).
    #[serde(default)]
    pub check_minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            brief_times: Vec::new(),
            idle_minutes: 5,
            calendar_write: false,
            gmail_write: false,
            chat_write: false,
            check_minutes: 0,
        }
    }
}

fn is_valid_time(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return false;
    }
    if !b[0].is_ascii_digit()
        || !b[1].is_ascii_digit()
        || !b[3].is_ascii_digit()
        || !b[4].is_ascii_digit()
    {
        return false;
    }
    let hour = (b[0] - b'0') * 10 + (b[1] - b'0');
    let minute = (b[3] - b'0') * 10 + (b[4] - b'0');
    hour < 24 && minute < 60
}

fn normalize_brief_times(times: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(times.len());
    for t in times {
        if !is_valid_time(t) {
            return Err("Brief times must use HH:MM (24-hour).".to_string());
        }
        out.push(t.clone());
    }
    out.sort();
    out.dedup();
    if out.len() > MAX_BRIEF_TIMES {
        return Err("You can pick at most 4 brief times.".to_string());
    }
    Ok(out)
}

pub async fn load_settings(pool: &SqlitePool) -> Result<Settings, String> {
    let defaults = Settings::default();
    let enabled = db::load_setting(pool, ENABLED_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .is_some_and(|v| matches!(v.trim(), "true" | "1"));

    let brief_times = match db::load_setting(pool, BRIEF_TIMES_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
    {
        Some(raw) if !raw.trim().is_empty() => match serde_json::from_str::<Vec<String>>(&raw) {
            Ok(list) => {
                let mut valid: Vec<String> =
                    list.into_iter().filter(|t| is_valid_time(t)).collect();
                valid.sort();
                valid.dedup();
                valid.truncate(MAX_BRIEF_TIMES);
                valid
            }
            Err(_) => defaults.brief_times,
        },
        _ => defaults.brief_times,
    };

    let idle_minutes = db::load_setting(pool, IDLE_MINUTES_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map(|n| n.clamp(MIN_IDLE_MINUTES, MAX_IDLE_MINUTES))
        .unwrap_or(defaults.idle_minutes);

    let calendar_write = db::load_setting(pool, CALENDAR_WRITE_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .is_some_and(|v| matches!(v.trim(), "true" | "1"));

    let gmail_write = db::load_setting(pool, GMAIL_WRITE_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .is_some_and(|v| matches!(v.trim(), "true" | "1"));
    let chat_write = db::load_setting(pool, CHAT_WRITE_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .is_some_and(|v| matches!(v.trim(), "true" | "1"));

    let check_minutes = db::load_setting(pool, CHECK_MINUTES_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| VALID_CHECK_MINUTES.contains(n))
        .unwrap_or(defaults.check_minutes);

    Ok(Settings {
        enabled,
        brief_times,
        idle_minutes,
        calendar_write,
        gmail_write,
        chat_write,
        check_minutes,
    })
}

pub async fn save_settings(pool: &SqlitePool, settings: &Settings) -> Result<(), String> {
    if !(MIN_IDLE_MINUTES..=MAX_IDLE_MINUTES).contains(&settings.idle_minutes) {
        return Err("Idle time must be between 1 and 120 minutes.".to_string());
    }
    if !VALID_CHECK_MINUTES.contains(&settings.check_minutes) {
        return Err("Check interval must be 0, 15, 30, or 60 minutes.".to_string());
    }
    let brief_times = normalize_brief_times(&settings.brief_times)?;
    let brief_json =
        serde_json::to_string(&brief_times).map_err(|_| "Internal error.".to_string())?;
    let enabled = if settings.enabled { "true" } else { "false" };
    let idle = settings.idle_minutes.to_string();
    let calendar_write = if settings.calendar_write {
        "true"
    } else {
        "false"
    };
    let check_minutes = settings.check_minutes.to_string();

    for (key, value) in [
        (ENABLED_KEY, enabled),
        (BRIEF_TIMES_KEY, brief_json.as_str()),
        (IDLE_MINUTES_KEY, idle.as_str()),
        (CALENDAR_WRITE_KEY, calendar_write),
        (
            GMAIL_WRITE_KEY,
            if settings.gmail_write {
                "true"
            } else {
                "false"
            },
        ),
        (
            CHAT_WRITE_KEY,
            if settings.chat_write { "true" } else { "false" },
        ),
        (CHECK_MINUTES_KEY, check_minutes.as_str()),
    ] {
        db::save_setting(pool, key, value)
            .await
            .map_err(|_| "Internal error.".to_string())?;
    }
    Ok(())
}

async fn router_from_config(state: &AppState) -> Result<(Router, String), String> {
    let cfg = get_llm_config_logic(state.secret_store.clone(), &state.pool)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Configure llama.cpp in Settings first.".to_string())?;
    if cfg.model.trim().is_empty() {
        return Err("Choose a model in Settings first.".to_string());
    }
    let store = state.secret_store.clone();
    let api_key = tokio::task::spawn_blocking(move || store.get(LLM_API_KEY_ACCOUNT))
        .await
        .map_err(|_| "Internal error.".to_string())?
        .map_err(|_| "Could not access secure storage.".to_string())?;
    let router = Router::new(&cfg.base_url, api_key).map_err(|e| e.to_string())?;
    Ok((router, cfg.model))
}

pub async fn connect(state: &AppState) -> Result<(Router, String), String> {
    state.require(ModuleId::Llm).map_err(|e| e.to_string())?;
    let settings = load_settings(&state.pool).await?;
    if !settings.enabled {
        return Err(OFF_MSG.to_string());
    }
    // Background model work (brief, mail checks, summaries) is the desktop's job.
    if super::remote_model::is_on(&state.pool).await? {
        return Err(DESKTOP_MSG.to_string());
    }
    router_from_config(state).await
}

fn record_loaded(
    assistant: &AssistantState,
    router: &Router,
    model: &str,
    loaded_by_us: bool,
    now: Instant,
) {
    let mut slot = assistant.loaded.lock().unwrap_or_else(|e| e.into_inner());
    if loaded_by_us {
        *slot = Some(Loaded {
            router: router.clone(),
            model: model.to_string(),
            last_used: now,
        });
    } else if let Some(existing) = slot.as_mut() {
        if existing.model == model {
            existing.last_used = now;
        }
    }
}

fn touch_loaded(assistant: &AssistantState, model: &str, now: Instant) {
    let mut slot = assistant.loaded.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = slot.as_mut() {
        if existing.model == model {
            existing.last_used = now;
        }
    }
}

fn owned(assistant: &AssistantState) -> Option<(Router, String, Instant)> {
    let slot = assistant.loaded.lock().unwrap_or_else(|e| e.into_inner());
    slot.as_ref()
        .map(|l| (l.router.clone(), l.model.clone(), l.last_used))
}

/// Unloading takes a moment; give it up to ten checks.
async fn wait_unloaded(router: &Router, model: &str, timing: LoadTiming) {
    for _ in 0..10 {
        match router.models().await {
            Ok(list)
                if list.iter().any(|m| {
                    m.id == model && !matches!(m.state, ModelState::Unloaded | ModelState::Failed)
                }) =>
            {
                tokio::time::sleep(timing.poll).await;
            }
            _ => return,
        }
    }
}

pub(crate) fn clear_owned_if(assistant: &AssistantState, model: &str) {
    let mut slot = assistant.loaded.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|l| l.model == model) {
        *slot = None;
    }
}

/// Unload the model Astryn owns when the caller already holds `assistant.busy`.
pub(crate) async fn unload_owned_unlocked(state: &AppState) {
    let Some((router, model, _)) = owned(&state.assistant) else {
        return;
    };
    let _ = router.unload(&model).await;
    clear_owned_if(&state.assistant, &model);
}

/// Counted while a chat answer is wanted; see `AssistantState::chatting`.
pub(crate) struct Chatting<'a>(&'a AtomicUsize);

impl Drop for Chatting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Working<'a>(&'a AtomicBool);

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl AssistantState {
    /// Hold this for a chat answer, so a click on Stop or Unload never cuts it off.
    pub(crate) fn chatting(&self) -> Chatting<'_> {
        self.chats.fetch_add(1, Ordering::SeqCst);
        Chatting(&self.chats)
    }

    /// Run a job that `claim` may cancel. The caller holds `busy`.
    async fn interruptible<T>(
        &self,
        job: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        let interrupted = self.interrupt.notified();
        tokio::pin!(interrupted);
        interrupted.as_mut().enable();
        self.working.store(true, Ordering::SeqCst);
        let _working = Working(&self.working);
        tokio::select! {
            out = job => out,
            _ = interrupted => Err("Stopped.".to_string()),
        }
    }

    /// The model, for a click that stops or swaps it. A background job gives
    /// way; a chat answer does not, and then this is `None`.
    pub(crate) async fn claim(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        if let Ok(guard) = self.busy.try_lock() {
            return Some(guard);
        }
        if self.chats.load(Ordering::SeqCst) > 0 || !self.working.load(Ordering::SeqCst) {
            return None;
        }
        self.interrupt.notify_waiters();
        tokio::time::timeout(Duration::from_secs(5), self.busy.lock())
            .await
            .ok()
    }
}

pub(crate) async fn with_model_timed<T, F, Fut>(
    state: &AppState,
    replace: bool,
    timing: LoadTiming,
    keep_going: &(dyn Fn() -> bool + Send + Sync),
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Router, String) -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let (router, model) = connect(state).await?;
    let _guard = state.assistant.busy.lock().await;
    if !keep_going() {
        return Err("Stopped.".to_string());
    }
    let job = run_loaded(state, router, model, replace, timing, keep_going, work);
    state.assistant.interruptible(job).await
}

/// Load the model (starting the server if it is down) and run `work`. The caller
/// holds `assistant.busy`.
async fn run_loaded<T, F, Fut>(
    state: &AppState,
    mut router: Router,
    model: String,
    replace: bool,
    timing: LoadTiming,
    keep_going: &(dyn Fn() -> bool + Send + Sync),
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Router, String) -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    // The owner picked another model: the one Astryn loaded before makes room.
    let previous = owned(&state.assistant).filter(|(_, m, _)| *m != model);
    if let Some((old_router, old_model, _)) = previous {
        if old_router.unload(&old_model).await.is_ok() {
            clear_owned_if(&state.assistant, &old_model);
            wait_unloaded(&old_router, &old_model, timing).await;
        }
    }
    let mut loaded = router
        .ensure_loaded(&model, replace, timing, keep_going)
        .await;
    if matches!(loaded, Err(RouterError::Down)) {
        if state
            .model_server
            .ensure_running_for_engine(state, &router, keep_going)
            .await?
        {
            // Starting the server may have generated and stored a new API key.
            router = router_from_config(state).await?.0;
        }
        loaded = router
            .ensure_loaded(&model, replace, timing, keep_going)
            .await;
    }
    let loaded_by_us = loaded.map_err(|e| e.to_string())?;
    record_loaded(
        &state.assistant,
        &router,
        &model,
        loaded_by_us,
        Instant::now(),
    );
    let result = work(router, model.clone()).await;
    touch_loaded(&state.assistant, &model, Instant::now());
    result
}

pub async fn with_model<T, F, Fut>(
    state: &AppState,
    replace: bool,
    keep_going: &(dyn Fn() -> bool + Send + Sync),
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Router, String) -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    with_model_timed(state, replace, LoadTiming::default(), keep_going, work).await
}

/// Like `with_model`, but never waits if the assistant is already busy.
pub(crate) async fn try_with_model_timed<T, F, Fut>(
    state: &AppState,
    replace: bool,
    timing: LoadTiming,
    keep_going: &(dyn Fn() -> bool + Send + Sync),
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Router, String) -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    let (router, model) = connect(state).await?;
    let Ok(_guard) = state.assistant.busy.try_lock() else {
        return Err(BUSY_MSG.to_string());
    };
    if !keep_going() {
        return Err("Stopped.".to_string());
    }
    let job = run_loaded(state, router, model, replace, timing, keep_going, work);
    state.assistant.interruptible(job).await
}

pub async fn try_with_model<T, F, Fut>(
    state: &AppState,
    replace: bool,
    keep_going: &(dyn Fn() -> bool + Send + Sync),
    work: F,
) -> Result<T, String>
where
    F: FnOnce(Router, String) -> Fut,
    Fut: Future<Output = Result<T, String>>,
{
    try_with_model_timed(state, replace, LoadTiming::default(), keep_going, work).await
}

pub async fn unload_if_idle(state: &AppState, now: Instant) {
    let Ok(_guard) = state.assistant.busy.try_lock() else {
        return;
    };
    let Some((router, model, last_used)) = owned(&state.assistant) else {
        return;
    };
    let Ok(settings) = load_settings(&state.pool).await else {
        return;
    };
    let idle = Duration::from_secs(u64::from(settings.idle_minutes) * 60);
    if now.saturating_duration_since(last_used) < idle {
        return;
    }
    let Ok(list) = router.models().await else {
        return;
    };
    match list.iter().find(|m| m.id == model).map(|m| m.state) {
        Some(ModelState::Loaded | ModelState::Sleeping) => {
            if router.unload(&model).await.is_ok() {
                clear_owned_if(&state.assistant, &model);
            }
        }
        Some(ModelState::Loading) => {}
        Some(ModelState::Unloaded | ModelState::Failed) | None => {
            clear_owned_if(&state.assistant, &model);
        }
    }
}

pub async fn shut_down(state: &AppState) {
    state.assistant.generation.fetch_add(1, Ordering::SeqCst);
    let _guard = state.assistant.busy.lock().await;
    unload_owned_unlocked(state).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_click_takes_the_model_from_a_background_job_but_not_from_a_chat() {
        let assistant = std::sync::Arc::new(AssistantState::default());
        let held = assistant.clone();
        let job = tokio::spawn(async move {
            let _guard = held.busy.lock().await;
            held.interruptible(std::future::pending::<Result<(), String>>())
                .await
        });
        while !assistant.working.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }

        let chat = assistant.chatting();
        assert!(assistant.claim().await.is_none());
        drop(chat);
        assert!(assistant.claim().await.is_some());
        assert_eq!(job.await.unwrap(), Err("Stopped.".to_string()));
    }
    use crate::commands::reports::{
        set_llm_config_logic, LLM_BASE_URL_KEY, LLM_MODEL_KEY, LLM_PROVIDER_KEY,
    };
    use crate::commands::test_state;
    use serde_json::{json, Value};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    #[derive(Debug, Clone)]
    struct Recorded {
        line: String,
        body: String,
    }

    async fn read_request(sock: &mut TcpStream) -> Option<(String, String)> {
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
        let line = head.lines().next()?.trim_end_matches('\r').to_string();
        let content_len = head
            .lines()
            .skip(1)
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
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
        let body =
            String::from_utf8_lossy(&buf[header_end..(header_end + content_len).min(buf.len())])
                .into_owned();
        Some((line, body))
    }

    async fn serve(responses: Vec<(&'static str, Value)>) -> (String, Arc<Mutex<Vec<Recorded>>>) {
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
                rec.lock().unwrap().push(Recorded { line, body });
                let (status, payload) = queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(("500 Internal Server Error", json!({})));
                let bytes = payload.to_string();
                let resp = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{bytes}",
                    bytes.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            }
        });
        (format!("http://{addr}"), recorded)
    }

    fn models_json(id: &str, state: &str) -> Value {
        json!({ "data": [{ "id": id, "status": { "value": state } }] })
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

    async fn configure_provider(state: &AppState, provider: &str, url: &str) {
        if provider == "llamacpp" {
            set_llm_config_logic(
                state.secret_store.clone(),
                &state.pool,
                url.to_string(),
                "ours".to_string(),
                Some("secret-key".to_string()),
            )
            .await
            .unwrap();
        } else {
            db::save_setting(&state.pool, LLM_PROVIDER_KEY, provider)
                .await
                .unwrap();
            db::save_setting(&state.pool, LLM_BASE_URL_KEY, url)
                .await
                .unwrap();
            db::save_setting(&state.pool, LLM_MODEL_KEY, "ours")
                .await
                .unwrap();
            state
                .secret_store
                .set(LLM_API_KEY_ACCOUNT, "secret-key")
                .unwrap();
        }
    }

    #[tokio::test]
    async fn settings_round_trip_and_reject_bad_times_or_idle() {
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        assert_eq!(
            load_settings(&state.pool).await.unwrap(),
            Settings::default()
        );

        let saved = Settings {
            enabled: true,
            brief_times: vec![
                "18:30".to_string(),
                "08:00".to_string(),
                "08:00".to_string(),
                "12:15".to_string(),
            ],
            idle_minutes: 15,
            calendar_write: true,
            gmail_write: false,
            chat_write: false,
            check_minutes: 30,
        };
        save_settings(&state.pool, &saved).await.unwrap();
        assert_eq!(
            load_settings(&state.pool).await.unwrap(),
            Settings {
                enabled: true,
                brief_times: vec![
                    "08:00".to_string(),
                    "12:15".to_string(),
                    "18:30".to_string(),
                ],
                idle_minutes: 15,
                calendar_write: true,
                gmail_write: false,
                chat_write: false,
                check_minutes: 30,
            }
        );

        // Allowed check intervals.
        for mins in [0, 15, 30, 60] {
            save_settings(
                &state.pool,
                &Settings {
                    check_minutes: mins,
                    ..Settings::default()
                },
            )
            .await
            .unwrap();
            assert_eq!(
                load_settings(&state.pool).await.unwrap().check_minutes,
                mins
            );
        }
        for bad_mins in [1, 10, 45, 120] {
            assert!(save_settings(
                &state.pool,
                &Settings {
                    check_minutes: bad_mins,
                    ..Settings::default()
                },
            )
            .await
            .is_err());
        }

        // Empty list and boundary idle values are allowed.
        for idle in [1, 120] {
            save_settings(
                &state.pool,
                &Settings {
                    enabled: false,
                    brief_times: Vec::new(),
                    idle_minutes: idle,
                    calendar_write: false,
                    gmail_write: false,
                    chat_write: false,
                    check_minutes: 0,
                },
            )
            .await
            .unwrap();
            assert_eq!(load_settings(&state.pool).await.unwrap().idle_minutes, idle);
            assert!(!load_settings(&state.pool).await.unwrap().calendar_write);
        }

        for bad in ["24:00", "09:60", "9:00", "09:00:00", "nope", "", "09:00 "] {
            let err = save_settings(
                &state.pool,
                &Settings {
                    enabled: true,
                    brief_times: vec![bad.to_string()],
                    idle_minutes: 5,
                    calendar_write: false,
                    gmail_write: false,
                    chat_write: false,
                    check_minutes: 0,
                },
            )
            .await;
            assert!(err.is_err(), "expected bad time {bad:?} to fail");
        }

        // At most 4 unique times.
        assert!(save_settings(
            &state.pool,
            &Settings {
                enabled: true,
                brief_times: vec![
                    "08:00".to_string(),
                    "09:00".to_string(),
                    "10:00".to_string(),
                    "11:00".to_string(),
                    "12:00".to_string(),
                ],
                idle_minutes: 5,
                calendar_write: false,
                gmail_write: false,
                chat_write: false,
                check_minutes: 0,
            },
        )
        .await
        .is_err());

        for bad_idle in [0, 121] {
            assert!(save_settings(
                &state.pool,
                &Settings {
                    enabled: true,
                    brief_times: vec!["09:00".to_string()],
                    idle_minutes: bad_idle,
                    calendar_write: false,
                    gmail_write: false,
                    chat_write: false,
                    check_minutes: 0,
                },
            )
            .await
            .is_err());
        }
    }

    #[tokio::test]
    async fn disabled_module_off_and_other_provider_make_zero_requests() {
        let (url, recorded) = serve(vec![]).await;

        // Module off.
        let (_d1, state_off) = test_state(&[]).await;
        save_settings(
            &state_off.pool,
            &Settings {
                enabled: true,
                ..Settings::default()
            },
        )
        .await
        .unwrap();
        configure_provider(&state_off, "llamacpp", &url).await;
        assert!(connect(&state_off).await.is_err());

        // Assistant disabled.
        let (_d2, state_disabled) = test_state(&[ModuleId::Llm]).await;
        configure_provider(&state_disabled, "llamacpp", &url).await;
        let err = connect(&state_disabled).await.err().unwrap();
        assert_eq!(err, OFF_MSG);

        // Other provider.
        let (_d3, state_other) = test_state(&[ModuleId::Llm]).await;
        save_settings(
            &state_other.pool,
            &Settings {
                enabled: true,
                ..Settings::default()
            },
        )
        .await
        .unwrap();
        configure_provider(&state_other, "openai", &url).await;
        assert!(connect(&state_other).await.is_err());

        assert!(recorded.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn never_unloads_a_model_it_did_not_load() {
        let (url, recorded) = serve(vec![("200 OK", models_json("ours", "loaded"))]).await;
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        save_settings(
            &state.pool,
            &Settings {
                enabled: true,
                idle_minutes: 1,
                ..Settings::default()
            },
        )
        .await
        .unwrap();
        configure_provider(&state, "llamacpp", &url).await;

        let got = with_model_timed(
            &state,
            false,
            fast_timing(),
            &always,
            |_, model| async move { Ok(model) },
        )
        .await
        .unwrap();
        assert_eq!(got, "ours");
        assert!(state.assistant.loaded.lock().unwrap().is_none());

        unload_if_idle(&state, Instant::now() + Duration::from_secs(3600)).await;
        let gen_before = state.assistant.generation.load(Ordering::SeqCst);
        shut_down(&state).await;
        assert_eq!(
            state.assistant.generation.load(Ordering::SeqCst),
            gen_before + 1
        );

        let log = recorded.lock().unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].line, "GET /models HTTP/1.1");
    }

    #[tokio::test]
    async fn unloads_its_own_model_after_idle_and_not_while_busy() {
        let (url, recorded) = serve(vec![
            ("200 OK", models_json("ours", "unloaded")),
            ("200 OK", json!({})),
            ("200 OK", models_json("ours", "loaded")),
            ("200 OK", models_json("ours", "loaded")),
            ("200 OK", json!({})),
        ])
        .await;
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        save_settings(
            &state.pool,
            &Settings {
                enabled: true,
                idle_minutes: 5,
                ..Settings::default()
            },
        )
        .await
        .unwrap();
        configure_provider(&state, "llamacpp", &url).await;

        with_model_timed(&state, false, fast_timing(), &always, |_, _| async move {
            Ok(())
        })
        .await
        .unwrap();

        let last_used = state
            .assistant
            .loaded
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .last_used;

        // Before idle threshold: no unload.
        unload_if_idle(&state, last_used + Duration::from_secs(4 * 60 + 59)).await;
        assert!(state.assistant.loaded.lock().unwrap().is_some());

        // Past idle threshold, but busy: no unload.
        let busy_guard = state.assistant.busy.lock().await;
        unload_if_idle(&state, last_used + Duration::from_secs(10 * 60)).await;
        assert!(state.assistant.loaded.lock().unwrap().is_some());
        drop(busy_guard);

        // Past idle threshold and idle: checks /models then unloads.
        unload_if_idle(&state, last_used + Duration::from_secs(5 * 60)).await;
        assert!(state.assistant.loaded.lock().unwrap().is_none());

        // Second call is a no-op.
        unload_if_idle(&state, last_used + Duration::from_secs(20 * 60)).await;

        let log = recorded.lock().unwrap();
        let lines: Vec<&str> = log.iter().map(|r| r.line.as_str()).collect();
        assert_eq!(
            lines,
            vec![
                "GET /models HTTP/1.1",
                "POST /models/load HTTP/1.1",
                "GET /models HTTP/1.1",
                "GET /models HTTP/1.1",
                "POST /models/unload HTTP/1.1",
            ]
        );
        assert_eq!(
            serde_json::from_str::<Value>(&log[4].body).unwrap(),
            json!({ "model": "ours" })
        );
    }

    #[tokio::test]
    async fn owned_model_is_unloaded_even_after_the_provider_changed() {
        let (url, recorded) = serve(vec![
            ("200 OK", models_json("ours", "unloaded")),
            ("200 OK", json!({})),
            ("200 OK", models_json("ours", "loaded")),
            ("200 OK", json!({})),
        ])
        .await;
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        let on = Settings {
            enabled: true,
            ..Settings::default()
        };
        save_settings(&state.pool, &on).await.unwrap();
        configure_provider(&state, "llamacpp", &url).await;
        with_model_timed(&state, false, fast_timing(), &always, |_, _| async move {
            Ok(())
        })
        .await
        .unwrap();
        configure_provider(&state, "ollama", "http://localhost:11434").await;
        shut_down(&state).await;
        assert_eq!(
            recorded.lock().unwrap().last().unwrap().line,
            "POST /models/unload HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn shut_down_unloads_owned_model_and_clears_state() {
        let (url, recorded) = serve(vec![
            ("200 OK", models_json("ours", "unloaded")),
            ("200 OK", json!({})),
            ("200 OK", models_json("ours", "loaded")),
            ("200 OK", json!({})),
        ])
        .await;
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        save_settings(
            &state.pool,
            &Settings {
                enabled: true,
                idle_minutes: 30,
                ..Settings::default()
            },
        )
        .await
        .unwrap();
        configure_provider(&state, "llamacpp", &url).await;

        with_model_timed(&state, false, fast_timing(), &always, |_, _| async move {
            Ok(())
        })
        .await
        .unwrap();
        assert!(state.assistant.loaded.lock().unwrap().is_some());

        shut_down(&state).await;
        assert!(state.assistant.loaded.lock().unwrap().is_none());
        assert_eq!(state.assistant.generation.load(Ordering::SeqCst), 1);

        let log = recorded.lock().unwrap();
        assert_eq!(log.last().unwrap().line, "POST /models/unload HTTP/1.1");
        assert_eq!(
            serde_json::from_str::<Value>(&log.last().unwrap().body).unwrap(),
            json!({ "model": "ours" })
        );
    }
}
