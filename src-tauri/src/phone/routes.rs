//! HTTP routes, static asset trait, backend seam, and request/response handling
//! for the phone web server.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Extension, FromRequest, Path, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response, Sse};
use axum::routing::{delete, get, post, MethodRouter};
use axum::Router;
use futures_util::future::BoxFuture;
use futures_util::stream;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager};
use time::OffsetDateTime;
use tokio::sync::{broadcast, mpsc, watch};

use super::events::{self, Events, PhoneEvent, SessionGone};
use super::guard::{self, SessionId, SESSION_COOKIE_NAME};
use super::pairing::Pairing;
use super::{push, store};
use crate::assistant::remote_model::{self, ModelError, ModelLine, ModelRequest, ModelView};
use crate::assistant::router::ChatEvent;
use crate::assistant::triage::RankedItem;
use crate::assistant::{approvals, channels, chat, store as assistant_store, triage};
use crate::commands::assistant::{
    assistant_history_logic, assistant_status_logic, cancel_chat_logic,
    complete_assistant_reminder_logic, label_attention_logic, list_assistant_approvals_logic,
    ApprovalView, AssistantStatus,
};
use crate::commands::news::{list_news_logic, NewsPage};
use crate::commands::phone::PHONE_CHANGED_EVENT;
use crate::commands::{AppState, CmdError};
use crate::google::calendar;
use crate::modules::ModuleId;
use crate::news;

const MODEL_HEARTBEAT: Duration = Duration::from_secs(5);
const WRONG_CODE_DELAY: Duration = Duration::from_millis(500);
const OTHER_MODEL_MSG: &str = "Another model is loaded on your PC.";
const NEWS_OFF_MSG: &str = "News is turned off on your PC.";

/// Single source of truth for every route served by the phone server.
pub const ROUTES: &[(&str, &str)] = &[
    ("GET", "/"),
    ("GET", "/manifest.webmanifest"),
    ("GET", "/sw.js"),
    ("GET", "/phone-assets/{file}"),
    ("POST", "/api/pair"),
    ("GET", "/api/state"),
    ("GET", "/api/brief"),
    ("GET", "/api/attention"),
    ("POST", "/api/attention/label"),
    ("GET", "/api/chat"),
    ("POST", "/api/chat"),
    ("POST", "/api/chat/cancel"),
    ("GET", "/api/channels"),
    ("POST", "/api/channels"),
    ("POST", "/api/channels/{id}"),
    ("DELETE", "/api/channels/{id}"),
    ("POST", "/api/channels/{id}/read"),
    ("GET", "/api/events"),
    ("GET", "/api/approvals"),
    ("POST", "/api/approvals/{id}"),
    ("GET", "/api/reminders"),
    ("POST", "/api/reminders/{id}/done"),
    ("GET", "/api/work"),
    ("GET", "/api/news"),
    ("GET", "/api/news/image/{id}"),
    ("POST", "/api/news/{id}/save"),
    ("POST", "/api/news/{id}/summary"),
    ("POST", "/api/news/refresh"),
    ("POST", "/api/push"),
    ("DELETE", "/api/push"),
    ("POST", "/api/logout"),
    ("GET", "/api/model"),
    ("POST", "/api/model/chat"),
];

/// Static asset source for the phone PWA.
pub trait Assets: Send + Sync + 'static {
    fn get(&self, path: &str) -> Option<(Vec<u8>, String)>;
}

/// Real asset source backed by Tauri's embedded asset resolver.
pub struct TauriAssets {
    app: AppHandle,
}

impl TauriAssets {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl Assets for TauriAssets {
    fn get(&self, path: &str) -> Option<(Vec<u8>, String)> {
        let asset = self.app.asset_resolver().get(path.to_string())?;
        Some((asset.bytes, asset.mime_type))
    }
}

/// App logic seam used by route handlers (Tauri in production, fakeable in tests).
pub trait Backend: Send + Sync + 'static {
    fn assistant_status(&self) -> BoxFuture<'static, Result<AssistantStatus, CmdError>>;
    fn latest_brief(
        &self,
    ) -> BoxFuture<'static, Result<Option<assistant_store::BriefRow>, CmdError>>;
    fn list_attention(&self) -> BoxFuture<'static, Result<Vec<RankedItem>, CmdError>>;
    fn label_attention(
        &self,
        item_key: String,
        urgent: bool,
    ) -> BoxFuture<'static, Result<(), CmdError>>;
    fn chat_history(
        &self,
        channel_id: i64,
    ) -> BoxFuture<'static, Result<Vec<assistant_store::MessageRow>, CmdError>>;
    /// Sends a phone chat message with `replace: false`.
    fn chat_send(
        &self,
        channel_id: i64,
        text: String,
        on_event: Box<dyn FnMut(ChatEvent) + Send>,
    ) -> BoxFuture<'static, Result<assistant_store::MessageRow, String>>;
    fn chat_cancel(&self);
    fn list_approvals(&self) -> BoxFuture<'static, Result<Vec<ApprovalView>, CmdError>>;
    fn approve(
        &self,
        id: i64,
        digest: String,
    ) -> BoxFuture<'static, Result<assistant_store::ApprovalRow, String>>;
    fn reject(&self, id: i64) -> BoxFuture<'static, Result<assistant_store::ApprovalRow, String>>;
    fn list_reminders(
        &self,
    ) -> BoxFuture<'static, Result<Vec<assistant_store::ReminderRow>, CmdError>>;
    fn complete_reminder(&self, id: i64) -> BoxFuture<'static, Result<bool, CmdError>>;
    fn news_active(&self) -> bool;
    /// The Work page. Empty unless the app provides it.
    fn work(&self) -> BoxFuture<'static, Result<serde_json::Value, CmdError>> {
        Box::pin(async { Ok(serde_json::json!({})) })
    }
    fn list_news(
        &self,
        topic: Option<String>,
        saved: bool,
        offset: usize,
    ) -> BoxFuture<'static, Result<NewsPage, CmdError>>;
    fn news_image(
        &self,
        article_id: i64,
    ) -> BoxFuture<'static, Result<Option<(Vec<u8>, &'static str)>, CmdError>>;
    fn set_news_saved(&self, id: i64, saved: bool) -> BoxFuture<'static, Result<bool, CmdError>>;
    fn summarise_news(&self, id: i64) -> BoxFuture<'static, Result<news::view::StoryView, String>>;
    fn start_news_refresh(&self) -> Result<(), CmdError>;
    fn phones_changed(&self) {}
    /// The model a paired computer can use. Off unless the app provides it.
    fn model_view(&self) -> BoxFuture<'static, ModelView> {
        Box::pin(async {
            ModelView {
                model: None,
                loaded: false,
                context: None,
                busy: false,
                on: false,
            }
        })
    }
    /// Runs the model for a paired computer and streams its words into `lines`.
    fn model_chat(
        &self,
        _request: ModelRequest,
        _keep_going: Arc<dyn Fn() -> bool + Send + Sync>,
        lines: mpsc::UnboundedSender<ModelLine>,
    ) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let _ = lines.send(ModelLine::Error {
                error: ModelError::Off,
            });
        })
    }
}

pub struct TauriBackend {
    app: AppHandle,
    pool: SqlitePool,
}

impl TauriBackend {
    pub fn new(app: AppHandle, pool: SqlitePool) -> Self {
        Self { app, pool }
    }
}

impl Backend for TauriBackend {
    fn assistant_status(&self) -> BoxFuture<'static, Result<AssistantStatus, CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            assistant_status_logic(&state).await
        })
    }

    fn latest_brief(
        &self,
    ) -> BoxFuture<'static, Result<Option<assistant_store::BriefRow>, CmdError>> {
        let pool = self.pool.clone();
        Box::pin(async move {
            assistant_store::latest_brief(&pool)
                .await
                .map_err(|_| CmdError::Internal)
        })
    }

    fn list_attention(&self) -> BoxFuture<'static, Result<Vec<RankedItem>, CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            triage::current_ranked(&state, OffsetDateTime::now_utc())
                .await
                .map_err(CmdError::Assistant)
        })
    }

    fn label_attention(
        &self,
        item_key: String,
        urgent: bool,
    ) -> BoxFuture<'static, Result<(), CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            label_attention_logic(&state, &item_key, urgent, OffsetDateTime::now_utc()).await
        })
    }

    fn chat_history(
        &self,
        channel_id: i64,
    ) -> BoxFuture<'static, Result<Vec<assistant_store::MessageRow>, CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            assistant_history_logic(&state, channel_id).await
        })
    }

    fn chat_send(
        &self,
        channel_id: i64,
        text: String,
        on_event: Box<dyn FnMut(ChatEvent) + Send>,
    ) -> BoxFuture<'static, Result<assistant_store::MessageRow, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let mut on_event = on_event;
            // A phone can't reach files on this computer, so it never names one.
            chat::send(&app, channel_id, text, false, None, &mut |event| {
                on_event(event)
            })
            .await
        })
    }

    fn chat_cancel(&self) {
        let state = self.app.state::<AppState>();
        cancel_chat_logic(&state);
    }

    fn list_approvals(&self) -> BoxFuture<'static, Result<Vec<ApprovalView>, CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            list_assistant_approvals_logic(&state).await
        })
    }

    fn approve(
        &self,
        id: i64,
        digest: String,
    ) -> BoxFuture<'static, Result<assistant_store::ApprovalRow, String>> {
        let app = self.app.clone();
        Box::pin(async move { approvals::approve(&app, id, &digest).await })
    }

    fn reject(&self, id: i64) -> BoxFuture<'static, Result<assistant_store::ApprovalRow, String>> {
        let app = self.app.clone();
        Box::pin(async move { approvals::reject(&app, id).await })
    }

    fn list_reminders(
        &self,
    ) -> BoxFuture<'static, Result<Vec<assistant_store::ReminderRow>, CmdError>> {
        let pool = self.pool.clone();
        Box::pin(async move {
            assistant_store::list_reminders(&pool)
                .await
                .map_err(|_| CmdError::Internal)
        })
    }

    fn complete_reminder(&self, id: i64) -> BoxFuture<'static, Result<bool, CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            complete_assistant_reminder_logic(&state, id).await
        })
    }

    fn news_active(&self) -> bool {
        self.app.state::<AppState>().module_active(ModuleId::News)
    }

    fn work(&self) -> BoxFuture<'static, Result<serde_json::Value, CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            let work = crate::agent_tools::work::overview(&app, &state).await;
            serde_json::to_value(work).map_err(|_| CmdError::Internal)
        })
    }

    fn list_news(
        &self,
        topic: Option<String>,
        saved: bool,
        offset: usize,
    ) -> BoxFuture<'static, Result<NewsPage, CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            state.require(ModuleId::News)?;
            list_news_logic(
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
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            state.require(ModuleId::News)?;
            let data_dir = app.path().app_data_dir().map_err(|_| CmdError::Internal)?;
            Ok(news::image::load(&data_dir, &state.pool, article_id).await)
        })
    }

    fn set_news_saved(&self, id: i64, saved: bool) -> BoxFuture<'static, Result<bool, CmdError>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            state.require(ModuleId::News)?;
            news::store::set_saved(&state.pool, id, saved)
                .await
                .map_err(|_| CmdError::Internal)
        })
    }

    fn summarise_news(&self, id: i64) -> BoxFuture<'static, Result<news::view::StoryView, String>> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            state.require(ModuleId::News).map_err(|e| e.to_string())?;
            news::summary::summarise(&state, id, false).await
        })
    }

    fn start_news_refresh(&self) -> Result<(), CmdError> {
        let state = self.app.state::<AppState>();
        state.require(ModuleId::News)?;
        let app = self.app.clone();
        tokio::spawn(async move {
            let _ = news::refresh::refresh_now(&app).await;
        });
        Ok(())
    }

    fn phones_changed(&self) {
        let _ = self.app.emit(PHONE_CHANGED_EVENT, ());
    }

    fn model_view(&self) -> BoxFuture<'static, ModelView> {
        let app = self.app.clone();
        Box::pin(async move { remote_model::desktop_view(&app.state::<AppState>()).await })
    }

    fn model_chat(
        &self,
        request: ModelRequest,
        keep_going: Arc<dyn Fn() -> bool + Send + Sync>,
        lines: mpsc::UnboundedSender<ModelLine>,
    ) -> BoxFuture<'static, ()> {
        let app = self.app.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            remote_model::desktop_chat(&state, request, keep_going.as_ref(), lines).await;
        })
    }
}

pub struct PhoneCtx {
    pub host: String,
    pub expected_origin: String,
    pub pool: SqlitePool,
    pub pairing: Arc<Pairing>,
    pub events: Arc<Events>,
    pub shutdown_rx: watch::Receiver<bool>,
    pub backend: Arc<dyn Backend>,
    pub assets: Arc<dyn Assets>,
    pub vapid: Option<Arc<push::Vapid>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairBody {
    code: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LabelBody {
    item_key: String,
    urgent: bool,
}

fn default_channel_id() -> i64 {
    channels::MAIN_ID
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChatBody {
    text: String,
    #[serde(default = "default_channel_id")]
    channel_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelBody {
    name: String,
    #[serde(default)]
    purpose: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalBody {
    decision: String,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PushBody {
    endpoint: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewsSaveBody {
    saved: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StateResponse {
    assistant: AssistantStatus,
    pending_approvals: i64,
    vapid_public_key: Option<String>,
    notifications: bool,
    chat_busy: bool,
    news: bool,
}

fn json_response<T: Serialize>(status: StatusCode, value: &T) -> Response {
    let body = match serde_json::to_string(value) {
        Ok(b) => b,
        Err(_) => return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    };
    Response::builder()
        .status(status)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )
        .body(Body::from(body))
        .unwrap_or_else(|_| guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."))
}

fn ok_empty() -> Response {
    json_response(StatusCode::OK, &json!({ "ok": true }))
}

fn session_cookie_header(token: &str) -> String {
    format!(
        "{SESSION_COOKIE_NAME}={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=7776000"
    )
}

fn clear_cookie_header() -> &'static str {
    "__Host-astryn=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0"
}

fn valid_asset_file(file: &str) -> bool {
    !file.is_empty()
        && !file.contains("..")
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn asset_response(ctx: &PhoneCtx, key: &str, cache_control: Option<&'static str>) -> Response {
    let Some((bytes, mime)) = ctx.assets.get(key) else {
        return guard::json_error(StatusCode::NOT_FOUND, "Not found.");
    };
    let content_type = HeaderValue::from_str(&mime)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type);
    if let Some(cc) = cache_control {
        builder = builder.header(header::CACHE_CONTROL, HeaderValue::from_static(cc));
    }
    builder
        .body(Body::from(bytes))
        .unwrap_or_else(|_| guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."))
}

async fn read_body_bytes(req: Request) -> Result<Bytes, Response> {
    match tokio::time::timeout(guard::BODY_READ_TIMEOUT, Bytes::from_request(req, &())).await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(rej)) => {
            if rej.into_response().status() == StatusCode::PAYLOAD_TOO_LARGE {
                Err(guard::json_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Request too large.",
                ))
            } else {
                Err(guard::json_error(
                    StatusCode::BAD_REQUEST,
                    "Invalid request.",
                ))
            }
        }
        Err(_) => Err(guard::json_error(
            StatusCode::REQUEST_TIMEOUT,
            "Request timed out.",
        )),
    }
}

async fn read_json<T: DeserializeOwned>(req: Request) -> Result<T, Response> {
    let bytes = read_body_bytes(req).await?;
    serde_json::from_slice(&bytes)
        .map_err(|_| guard::json_error(StatusCode::BAD_REQUEST, "Invalid request."))
}

fn chat_error_text(err: &str) -> &'static str {
    if err.starts_with("Another model is loaded:") {
        OTHER_MODEL_MSG
    } else if err == "Stopped." {
        "Stopped."
    } else if err == "The assistant is off." {
        "The assistant is off."
    } else if err == "The model server isn't running." {
        "The model server isn't running."
    } else if err == "The model server rejected the key." {
        "The model server rejected the key."
    } else if err == "That model isn't on the server." {
        "That model isn't on the server."
    } else if err == "The model couldn't be loaded." {
        "The model couldn't be loaded."
    } else if err == "The model took too long." {
        "The model took too long."
    } else if err == "Message must be 1 to 8,000 characters." {
        "Message must be 1 to 8,000 characters."
    } else if err == channels::NOT_FOUND_MSG {
        channels::NOT_FOUND_MSG
    } else if err == "Configure llama.cpp in Settings first."
        || err == "The assistant only uses llama.cpp on this computer."
        || err == "Choose a model in Settings first."
    {
        "The assistant is not configured on your PC."
    } else {
        "Could not get an answer."
    }
}

fn map_channel_error(err: &str) -> Response {
    if err == channels::NOT_FOUND_MSG {
        guard::json_error(StatusCode::NOT_FOUND, channels::NOT_FOUND_MSG)
    } else if err == channels::BAD_NAME_MSG {
        guard::json_error(StatusCode::BAD_REQUEST, channels::BAD_NAME_MSG)
    } else if err == channels::BAD_PURPOSE_MSG {
        guard::json_error(StatusCode::BAD_REQUEST, channels::BAD_PURPOSE_MSG)
    } else if err == channels::LIMIT_MSG {
        guard::json_error(StatusCode::BAD_REQUEST, channels::LIMIT_MSG)
    } else if err == channels::DUPLICATE_MSG {
        guard::json_error(StatusCode::BAD_REQUEST, channels::DUPLICATE_MSG)
    } else if err == channels::MAIN_PROTECTED_MSG {
        guard::json_error(StatusCode::BAD_REQUEST, channels::MAIN_PROTECTED_MSG)
    } else {
        guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.")
    }
}

fn parse_channel_query(query: Option<&str>) -> Option<i64> {
    let Some(q) = query else {
        return Some(channels::MAIN_ID);
    };
    if q.is_empty() {
        return Some(channels::MAIN_ID);
    }
    let mut found: Option<i64> = None;
    for pair in q.split('&') {
        let (key, val) = pair.split_once('=')?;
        if key != "channel" || found.is_some() {
            return None;
        }
        if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let id = val.parse::<i64>().ok()?;
        if id < 1 {
            return None;
        }
        found = Some(id);
    }
    found.or(Some(channels::MAIN_ID))
}

fn map_approval_error(err: &str) -> Response {
    if err == approvals::WRONG_DIGEST_MSG {
        guard::json_error(StatusCode::CONFLICT, approvals::WRONG_DIGEST_MSG)
    } else if err == approvals::ALREADY_HANDLED_MSG {
        guard::json_error(StatusCode::CONFLICT, approvals::ALREADY_HANDLED_MSG)
    } else if err == approvals::TOO_OLD_MSG {
        guard::json_error(StatusCode::CONFLICT, approvals::TOO_OLD_MSG)
    } else if err == approvals::MODULE_OFF_MSG {
        guard::json_error(StatusCode::CONFLICT, approvals::MODULE_OFF_MSG)
    } else if err == approvals::NOT_FOUND_MSG {
        guard::json_error(StatusCode::NOT_FOUND, approvals::NOT_FOUND_MSG)
    } else {
        guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.")
    }
}

async fn not_found() -> Response {
    guard::json_error(StatusCode::NOT_FOUND, "Not found.")
}

async fn get_index(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    asset_response(&ctx, "phone.html", None)
}

async fn get_manifest(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    asset_response(&ctx, "manifest.webmanifest", None)
}

async fn get_sw(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    asset_response(&ctx, "sw.js", Some("no-cache"))
}

async fn get_phone_asset(State(ctx): State<Arc<PhoneCtx>>, Path(file): Path<String>) -> Response {
    if !valid_asset_file(&file) {
        return guard::json_error(StatusCode::NOT_FOUND, "Not found.");
    }
    asset_response(&ctx, &format!("phone-assets/{file}"), None)
}

async fn post_pair(State(ctx): State<Arc<PhoneCtx>>, req: Request) -> Response {
    let body: PairBody = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    if !ctx.pairing.redeem(&body.code, Instant::now()) {
        tokio::time::sleep(WRONG_CODE_DELAY).await;
        return guard::json_error(StatusCode::FORBIDDEN, "Wrong or expired code.");
    }
    let Some(token) = store::new_token() else {
        return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.");
    };
    let token_hash = store::hash(&token);
    let now = calendar::format_instant(OffsetDateTime::now_utc());
    if store::create(&ctx.pool, &token_hash, &body.name, &now)
        .await
        .is_err()
    {
        return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.");
    }
    ctx.backend.phones_changed();
    let Ok(cookie) = HeaderValue::from_str(&session_cookie_header(&token)) else {
        return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.");
    };
    let mut resp = ok_empty();
    resp.headers_mut().insert(header::SET_COOKIE, cookie);
    resp
}

async fn get_state(
    State(ctx): State<Arc<PhoneCtx>>,
    Extension(SessionId(session_id)): Extension<SessionId>,
) -> Response {
    let assistant = match ctx.backend.assistant_status().await {
        Ok(s) => s,
        Err(_) => return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    };
    let pending_approvals = match sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM assistant_approvals WHERE status = 'pending'",
    )
    .fetch_one(&ctx.pool)
    .await
    {
        Ok(n) => n,
        Err(_) => return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    };
    let notifications = match sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM phone_push WHERE session_id = ?1)",
    )
    .bind(session_id)
    .fetch_one(&ctx.pool)
    .await
    {
        Ok(v) => v,
        Err(_) => return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    };
    json_response(
        StatusCode::OK,
        &StateResponse {
            assistant,
            pending_approvals,
            vapid_public_key: ctx.vapid.as_ref().map(|v| v.public_key()),
            notifications,
            chat_busy: ctx.events.is_chat_busy(),
            news: ctx.backend.news_active(),
        },
    )
}

async fn get_brief(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    match ctx.backend.latest_brief().await {
        Ok(brief) => json_response(StatusCode::OK, &brief),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn get_attention(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    match ctx.backend.list_attention().await {
        Ok(items) => json_response(StatusCode::OK, &items),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn post_attention_label(State(ctx): State<Arc<PhoneCtx>>, req: Request) -> Response {
    let body: LabelBody = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    match ctx
        .backend
        .label_attention(body.item_key, body.urgent)
        .await
    {
        Ok(()) => ok_empty(),
        Err(CmdError::InvalidInput) => guard::json_error(StatusCode::BAD_REQUEST, "Unknown item."),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn get_chat(State(ctx): State<Arc<PhoneCtx>>, req: Request) -> Response {
    let Some(channel_id) = parse_channel_query(req.uri().query()) else {
        return guard::json_error(StatusCode::BAD_REQUEST, "Invalid request.");
    };
    match channels::get(&ctx.pool, channel_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return guard::json_error(StatusCode::NOT_FOUND, channels::NOT_FOUND_MSG),
        Err(_) => return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
    match ctx.backend.chat_history(channel_id).await {
        Ok(messages) => json_response(StatusCode::OK, &messages),
        Err(CmdError::Assistant(msg)) if msg == channels::NOT_FOUND_MSG => {
            guard::json_error(StatusCode::NOT_FOUND, channels::NOT_FOUND_MSG)
        }
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn post_chat(State(ctx): State<Arc<PhoneCtx>>, req: Request) -> Response {
    let body: ChatBody = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let clean_text = match chat::validate_text(&body.text) {
        Ok(t) => t,
        Err(_) => {
            return guard::json_error(
                StatusCode::BAD_REQUEST,
                "Message must be 1 to 8,000 characters.",
            );
        }
    };
    let channel_id = body.channel_id;
    match channels::get(&ctx.pool, channel_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return guard::json_error(StatusCode::NOT_FOUND, channels::NOT_FOUND_MSG),
        Err(_) => return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
    let Some(busy_guard) = ctx.events.try_start_chat() else {
        return guard::json_error(StatusCode::CONFLICT, "Busy.");
    };
    if let Ok(status) = ctx.backend.assistant_status().await {
        if status.other_model.is_some() {
            return guard::json_error(StatusCode::CONFLICT, OTHER_MODEL_MSG);
        }
    }

    let events = Arc::clone(&ctx.events);
    let events_for_chunk = Arc::clone(&events);
    let fut = ctx.backend.chat_send(
        channel_id,
        clean_text,
        Box::new(move |event| {
            events_for_chunk.send(match event {
                ChatEvent::Text { delta } => PhoneEvent::ChatText { channel_id, delta },
                event => PhoneEvent::ChatActivity { channel_id, event },
            });
        }),
    );
    tokio::spawn(async move {
        let _busy = busy_guard;
        match fut.await {
            Ok(_) => events.send(PhoneEvent::ChatDone { channel_id }),
            Err(err) => events.send(PhoneEvent::ChatError {
                channel_id,
                error: chat_error_text(&err).to_string(),
            }),
        }
    });

    json_response(StatusCode::ACCEPTED, &json!({ "ok": true }))
}

async fn get_channels(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    match channels::list(&ctx.pool).await {
        Ok(rows) => json_response(StatusCode::OK, &rows),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn post_channel(State(ctx): State<Arc<PhoneCtx>>, req: Request) -> Response {
    let body: ChannelBody = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let now = calendar::format_instant(OffsetDateTime::now_utc());
    match channels::create(&ctx.pool, &body.name, &body.purpose, &now).await {
        Ok(view) => json_response(StatusCode::OK, &view),
        Err(err) => map_channel_error(&err),
    }
}

async fn post_channel_update(
    State(ctx): State<Arc<PhoneCtx>>,
    Path(id): Path<i64>,
    req: Request,
) -> Response {
    let body: ChannelBody = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    match channels::update(&ctx.pool, id, &body.name, &body.purpose).await {
        Ok(view) => json_response(StatusCode::OK, &view),
        Err(err) => map_channel_error(&err),
    }
}

async fn delete_channel(
    State(ctx): State<Arc<PhoneCtx>>,
    Path(id): Path<i64>,
    req: Request,
) -> Response {
    if let Err(resp) = read_body_bytes(req).await {
        return resp;
    }
    match channels::delete(&ctx.pool, id).await {
        Ok(()) => ok_empty(),
        Err(err) => map_channel_error(&err),
    }
}

async fn post_channel_read(
    State(ctx): State<Arc<PhoneCtx>>,
    Path(id): Path<i64>,
    req: Request,
) -> Response {
    if let Err(resp) = read_body_bytes(req).await {
        return resp;
    }
    match channels::mark_read(&ctx.pool, id).await {
        Ok(()) => ok_empty(),
        Err(err) => map_channel_error(&err),
    }
}

async fn post_chat_cancel(State(ctx): State<Arc<PhoneCtx>>, req: Request) -> Response {
    if let Err(resp) = read_body_bytes(req).await {
        return resp;
    }
    ctx.backend.chat_cancel();
    ok_empty()
}

async fn get_events(
    State(ctx): State<Arc<PhoneCtx>>,
    Extension(SessionId(session_id)): Extension<SessionId>,
) -> Response {
    let Some(guard) = ctx.events.try_open_stream(session_id) else {
        return guard::json_error(StatusCode::TOO_MANY_REQUESTS, "Too many open streams.");
    };
    let stream = ctx
        .events
        .stream(ctx.pool.clone(), session_id, ctx.shutdown_rx.clone(), guard);
    Sse::new(stream).into_response()
}

async fn get_approvals(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    match ctx.backend.list_approvals().await {
        Ok(rows) => json_response(StatusCode::OK, &rows),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

/// Runs a decision on its own task, so a phone that locks or loses signal can not cut it off halfway.
async fn run_to_end(
    decision: BoxFuture<'static, Result<assistant_store::ApprovalRow, String>>,
) -> Result<assistant_store::ApprovalRow, String> {
    tokio::spawn(decision)
        .await
        .unwrap_or_else(|_| Err("The decision failed.".to_string()))
}

async fn post_approval(
    State(ctx): State<Arc<PhoneCtx>>,
    Path(id): Path<i64>,
    req: Request,
) -> Response {
    let body: ApprovalBody = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let res = match body.decision.as_str() {
        "approve" => {
            let Some(digest) = body.digest else {
                return guard::json_error(StatusCode::BAD_REQUEST, "Invalid request.");
            };
            run_to_end(ctx.backend.approve(id, digest)).await
        }
        "reject" => run_to_end(ctx.backend.reject(id)).await,
        _ => return guard::json_error(StatusCode::BAD_REQUEST, "Invalid request."),
    };
    match res {
        Ok(row) => json_response(StatusCode::OK, &row),
        Err(err) => map_approval_error(&err),
    }
}

async fn get_reminders(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    match ctx.backend.list_reminders().await {
        Ok(rows) => json_response(StatusCode::OK, &rows),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn post_reminder_done(
    State(ctx): State<Arc<PhoneCtx>>,
    Path(id): Path<i64>,
    req: Request,
) -> Response {
    if let Err(resp) = read_body_bytes(req).await {
        return resp;
    }
    match ctx.backend.complete_reminder(id).await {
        Ok(true) => ok_empty(),
        Ok(false) => guard::json_error(StatusCode::NOT_FOUND, "Reminder not found."),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

fn news_summary_error_text(err: &str) -> &'static str {
    if err == news::summary::UNKNOWN_STORY_MSG {
        news::summary::UNKNOWN_STORY_MSG
    } else {
        chat_error_text(err)
    }
}

fn parse_news_query(query: Option<&str>) -> Option<(Option<String>, bool, usize)> {
    let mut topic: Option<String> = None;
    let mut saved = false;
    let mut offset = 0usize;
    let Some(q) = query.filter(|s| !s.is_empty()) else {
        return Some((None, false, 0));
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, val) = pair.split_once('=')?;
        match key {
            "topic" => {
                if !val.is_empty() {
                    if news::outlets::Topic::parse(val).is_none() {
                        return None;
                    }
                    topic = Some(val.to_string());
                }
            }
            "saved" => {
                saved = match val {
                    "" | "0" | "false" => false,
                    "1" | "true" => true,
                    _ => return None,
                };
            }
            "offset" => {
                if !val.is_empty() {
                    if !val.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    offset = val.parse::<usize>().ok()?;
                }
            }
            _ => return None,
        }
    }
    Some((topic, saved, offset))
}

async fn get_news(State(ctx): State<Arc<PhoneCtx>>, req: Request) -> Response {
    if !ctx.backend.news_active() {
        return guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG);
    }
    let Some((topic, saved, offset)) = parse_news_query(req.uri().query()) else {
        return guard::json_error(StatusCode::BAD_REQUEST, "Invalid request.");
    };
    match ctx.backend.list_news(topic, saved, offset).await {
        Ok(page) => json_response(StatusCode::OK, &page),
        Err(CmdError::ModuleDisabled) => guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn get_news_image(State(ctx): State<Arc<PhoneCtx>>, Path(id): Path<i64>) -> Response {
    if !ctx.backend.news_active() {
        return guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG);
    }
    match ctx.backend.news_image(id).await {
        Ok(Some((bytes, mime))) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, HeaderValue::from_static(mime))
            .header(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            )
            .header(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=86400"),
            )
            .body(Body::from(bytes))
            .unwrap_or_else(|_| {
                guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.")
            }),
        Ok(None) => guard::json_error(StatusCode::NOT_FOUND, "Image unavailable."),
        Err(CmdError::ModuleDisabled) => guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn post_news_save(
    State(ctx): State<Arc<PhoneCtx>>,
    Path(id): Path<i64>,
    req: Request,
) -> Response {
    if !ctx.backend.news_active() {
        return guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG);
    }
    let body: NewsSaveBody = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    match ctx.backend.set_news_saved(id, body.saved).await {
        Ok(true) => ok_empty(),
        Ok(false) => guard::json_error(StatusCode::NOT_FOUND, news::summary::UNKNOWN_STORY_MSG),
        Err(CmdError::ModuleDisabled) => guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn post_news_summary(
    State(ctx): State<Arc<PhoneCtx>>,
    Path(id): Path<i64>,
    req: Request,
) -> Response {
    if !ctx.backend.news_active() {
        return guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG);
    }
    if let Err(resp) = read_body_bytes(req).await {
        return resp;
    }
    match ctx.backend.summarise_news(id).await {
        Ok(view) => json_response(StatusCode::OK, &view),
        Err(err) if err == CmdError::ModuleDisabled.to_string() => {
            guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG)
        }
        Err(err) => guard::json_error(StatusCode::CONFLICT, news_summary_error_text(&err)),
    }
}

async fn post_news_refresh(State(ctx): State<Arc<PhoneCtx>>, req: Request) -> Response {
    if !ctx.backend.news_active() {
        return guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG);
    }
    if let Err(resp) = read_body_bytes(req).await {
        return resp;
    }
    match ctx.backend.start_news_refresh() {
        Ok(()) => json_response(StatusCode::OK, &json!({ "started": true })),
        Err(CmdError::ModuleDisabled) => guard::json_error(StatusCode::NOT_FOUND, NEWS_OFF_MSG),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn post_push(
    State(ctx): State<Arc<PhoneCtx>>,
    Extension(SessionId(session_id)): Extension<SessionId>,
    req: Request,
) -> Response {
    let body: PushBody = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Some(url) = push::valid_endpoint(&body.endpoint) else {
        return guard::json_error(StatusCode::BAD_REQUEST, "Invalid push address.");
    };
    if store::set_push(&ctx.pool, session_id, url.as_str())
        .await
        .is_err()
    {
        return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.");
    }
    ok_empty()
}

async fn delete_push(
    State(ctx): State<Arc<PhoneCtx>>,
    Extension(SessionId(session_id)): Extension<SessionId>,
    req: Request,
) -> Response {
    if let Err(resp) = read_body_bytes(req).await {
        return resp;
    }
    if store::clear_push(&ctx.pool, session_id).await.is_err() {
        return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.");
    }
    ok_empty()
}

async fn get_work(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    match ctx.backend.work().await {
        Ok(work) => axum::Json(work).into_response(),
        Err(_) => guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error."),
    }
}

async fn post_logout(
    State(ctx): State<Arc<PhoneCtx>>,
    Extension(SessionId(session_id)): Extension<SessionId>,
    req: Request,
) -> Response {
    if let Err(resp) = read_body_bytes(req).await {
        return resp;
    }
    if store::remove(&ctx.pool, session_id).await.is_err() {
        return guard::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error.");
    }
    ctx.events.end_session(session_id);
    ctx.backend.phones_changed();
    let mut resp = ok_empty();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static(clear_cookie_header()),
    );
    resp
}

async fn get_model(State(ctx): State<Arc<PhoneCtx>>) -> Response {
    json_response(StatusCode::OK, &ctx.backend.model_view().await)
}

struct ModelStream {
    lines: mpsc::UnboundedReceiver<ModelLine>,
    gone: broadcast::Receiver<SessionGone>,
    shutdown: watch::Receiver<bool>,
    session_id: i64,
}

/// One JSON line per piece of the answer, and blank lines while the model works
/// so that a dropped connection is noticed. Ends when the pairing is removed or
/// the server stops; dropping it stops the model.
async fn next_model_line(mut s: ModelStream) -> Option<(Result<Bytes, Infallible>, ModelStream)> {
    loop {
        tokio::select! {
            line = s.lines.recv() => {
                let mut bytes = serde_json::to_vec(&line?).ok()?;
                bytes.push(b'\n');
                return Some((Ok(Bytes::from(bytes)), s));
            }
            () = tokio::time::sleep(MODEL_HEARTBEAT) => {
                return Some((Ok(Bytes::from_static(b"\n")), s));
            }
            gone = s.gone.recv() => match gone {
                Ok(SessionGone::One(id)) if id != s.session_id => continue,
                _ => return None,
            },
            () = events::stopped(&mut s.shutdown) => return None,
        }
    }
}

async fn post_model_chat(
    State(ctx): State<Arc<PhoneCtx>>,
    Extension(SessionId(session_id)): Extension<SessionId>,
    req: Request,
) -> Response {
    let body: ModelRequest = match read_json(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    if !body.is_valid() {
        return guard::json_error(StatusCode::BAD_REQUEST, "Invalid request.");
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let stream = ModelStream {
        lines: rx,
        gone: ctx.events.watch_gone(),
        shutdown: ctx.shutdown_rx.clone(),
        session_id,
    };
    let watched = tx.clone();
    let keep_going: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || !watched.is_closed());
    tokio::spawn(ctx.backend.model_chat(body, keep_going, tx));
    let mut resp = Response::new(Body::from_stream(stream::unfold(stream, next_model_line)));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/x-ndjson"),
    );
    resp
}

fn route_method_router(method: &str, path: &str) -> MethodRouter<Arc<PhoneCtx>> {
    match (method, path) {
        ("GET", "/") => get(get_index),
        ("GET", "/manifest.webmanifest") => get(get_manifest),
        ("GET", "/sw.js") => get(get_sw),
        ("GET", "/phone-assets/{file}") => get(get_phone_asset),
        ("POST", "/api/pair") => post(post_pair),
        ("GET", "/api/state") => get(get_state),
        ("GET", "/api/brief") => get(get_brief),
        ("GET", "/api/attention") => get(get_attention),
        ("POST", "/api/attention/label") => post(post_attention_label),
        ("GET", "/api/chat") => get(get_chat),
        ("POST", "/api/chat") => post(post_chat),
        ("POST", "/api/chat/cancel") => post(post_chat_cancel),
        ("GET", "/api/channels") => get(get_channels),
        ("POST", "/api/channels") => post(post_channel),
        ("POST", "/api/channels/{id}") => post(post_channel_update),
        ("DELETE", "/api/channels/{id}") => delete(delete_channel),
        ("POST", "/api/channels/{id}/read") => post(post_channel_read),
        ("GET", "/api/events") => get(get_events),
        ("GET", "/api/approvals") => get(get_approvals),
        ("POST", "/api/approvals/{id}") => post(post_approval),
        ("GET", "/api/reminders") => get(get_reminders),
        ("POST", "/api/reminders/{id}/done") => post(post_reminder_done),
        ("GET", "/api/work") => get(get_work),
        ("GET", "/api/news") => get(get_news),
        ("GET", "/api/news/image/{id}") => get(get_news_image),
        ("POST", "/api/news/{id}/save") => post(post_news_save),
        ("POST", "/api/news/{id}/summary") => post(post_news_summary),
        ("POST", "/api/news/refresh") => post(post_news_refresh),
        ("POST", "/api/push") => post(post_push),
        ("DELETE", "/api/push") => delete(delete_push),
        ("POST", "/api/logout") => post(post_logout),
        ("GET", "/api/model") => get(get_model),
        // The one route that takes more than the usual 64 KB.
        ("POST", "/api/model/chat") => {
            post(post_model_chat).layer(DefaultBodyLimit::max(remote_model::MAX_REQUEST_BYTES))
        }
        _ => unreachable!("every ROUTES entry must map to a handler"),
    }
}

pub fn build_router(ctx: Arc<PhoneCtx>) -> Router {
    let mut by_path: Vec<(&'static str, MethodRouter<Arc<PhoneCtx>>)> = Vec::new();
    for &(method, path) in ROUTES {
        let mr = route_method_router(method, path);
        if let Some((_, existing)) = by_path.iter_mut().find(|(p, _)| *p == path) {
            let prev = std::mem::replace(existing, MethodRouter::new());
            *existing = prev.merge(mr);
        } else {
            by_path.push((path, mr));
        }
    }
    let mut router = Router::new();
    for (path, mr) in by_path {
        router = router.route(path, mr);
    }
    router
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(
            ctx.clone(),
            guard::middleware,
        ))
        .layer(DefaultBodyLimit::max(guard::MAX_BODY_BYTES))
        .with_state(ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_asset_file_rejects_traversal_and_unsafe_chars() {
        assert!(valid_asset_file("app.js"));
        assert!(valid_asset_file("style-1.2_a.css"));
        assert!(!valid_asset_file(""));
        assert!(!valid_asset_file(".."));
        assert!(!valid_asset_file("a..b.js"));
        assert!(!valid_asset_file("../index.html"));
        assert!(!valid_asset_file("a/b.js"));
        assert!(!valid_asset_file("a\\b.js"));
        assert!(!valid_asset_file("a%2eb.js"));
    }

    #[test]
    fn chat_error_text_never_leaks_model_names_or_internal_details() {
        assert_eq!(
            chat_error_text("Another model is loaded: secret-model-name"),
            OTHER_MODEL_MSG
        );
        assert_eq!(
            chat_error_text("SQLITE_CANTOPEN /Users/me/secret.db"),
            "Could not get an answer."
        );
        assert_eq!(
            chat_error_text(channels::NOT_FOUND_MSG),
            channels::NOT_FOUND_MSG
        );
    }

    #[test]
    fn parse_channel_query_defaults_and_rejects_bad_values() {
        assert_eq!(parse_channel_query(None), Some(channels::MAIN_ID));
        assert_eq!(parse_channel_query(Some("")), Some(channels::MAIN_ID));
        assert_eq!(parse_channel_query(Some("channel=1")), Some(1));
        assert_eq!(parse_channel_query(Some("channel=42")), Some(42));
        for bad in [
            "channel=0",
            "channel=-1",
            "channel=+1",
            "channel=abc",
            "channel=",
            "channel",
            "other=1",
            "channel=1&channel=2",
        ] {
            assert_eq!(parse_channel_query(Some(bad)), None, "{bad}");
        }
    }

    #[test]
    fn cookie_header_matches_exact_security_attributes() {
        assert_eq!(
            session_cookie_header("abc"),
            "__Host-astryn=abc; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=7776000"
        );
        assert_eq!(
            clear_cookie_header(),
            "__Host-astryn=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0"
        );
    }
}
