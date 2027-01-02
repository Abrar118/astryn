//! Mermaid diagrams are drawn by the app's own window, which already has
//! Mermaid: Rust asks for the SVG and waits for it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

pub const EVENT: &str = "files-render-mermaid";
const LIMIT: Duration = Duration::from_secs(15);
const FAILED_MSG: &str = "Mermaid couldn't draw that. Check the diagram's text.";
const NO_ANSWER_MSG: &str = "The app window didn't draw the diagram in time.";

static APP: OnceLock<AppHandle> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(1);
static WAITING: Mutex<Option<HashMap<u64, oneshot::Sender<Option<String>>>>> = Mutex::new(None);

pub fn set_app(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// The app, for work that has no handle of its own.
pub fn app() -> Option<&'static AppHandle> {
    APP.get()
}

#[derive(Clone, Serialize)]
struct Request<'a> {
    id: u64,
    code: &'a str,
}

fn waiting<R>(f: impl FnOnce(&mut HashMap<u64, oneshot::Sender<Option<String>>>) -> R) -> R {
    let mut guard = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// The window's answer: the SVG, or `None` when it couldn't draw.
pub fn answer(id: u64, svg: Option<String>) {
    if let Some(sender) = waiting(|w| w.remove(&id)) {
        let _ = sender.send(svg);
    }
}

pub async fn render(code: &str) -> Result<String, String> {
    let app = APP.get().ok_or_else(|| NO_ANSWER_MSG.to_string())?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (sender, receiver) = oneshot::channel();
    waiting(|w| w.insert(id, sender));
    let asked = app.emit(EVENT, Request { id, code });
    let answer = tokio::time::timeout(LIMIT, receiver).await;
    waiting(|w| w.remove(&id));
    match (asked, answer) {
        (Ok(()), Ok(Ok(Some(svg)))) => Ok(svg),
        (Ok(()), Ok(Ok(None))) => Err(FAILED_MSG.to_string()),
        _ => Err(NO_ANSWER_MSG.to_string()),
    }
}
