//! WhatsApp Web in its own window, one per account, each with its own login.
//!
//! Astryn loads WhatsApp's own page and reads only the window title to count
//! unread chats. It injects no script and stores no messages, and these windows
//! get no Tauri capability (only `main` has one).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub const URL: &str = "https://web.whatsapp.com/";
pub const ACCOUNTS_KEY: &str = "whatsapp_accounts";
pub const LABEL_PREFIX: &str = "whatsapp-";
pub const UNREAD_EVENT: &str = "whatsapp-unread";
pub const MAX_ACCOUNTS: usize = 5;
const MAX_NAME_CHARS: usize = 40;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Account {
    /// 32 hex characters: names the window, the data folder and the macOS data store.
    pub id: String,
    pub name: String,
}

/// Unread count per account id, as last read from each window's title.
#[derive(Default)]
pub struct Unread(pub Mutex<HashMap<String, u32>>);

pub fn new_id() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The 16 bytes behind an account id; `None` if it isn't one.
#[cfg(any(test, target_os = "macos"))]
pub fn store_id(id: &str) -> Option<[u8; 16]> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty() && name.chars().count() <= MAX_NAME_CHARS).then(|| name.to_string())
}

/// WhatsApp Web titles the page "(3) WhatsApp" while chats are unread.
pub fn unread_from_title(title: &str) -> u32 {
    title
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .and_then(|(count, _)| count.trim_end_matches('+').parse().ok())
        .unwrap_or(0)
}

/// Where a WhatsApp window may navigate: WhatsApp itself and in-page documents.
pub fn allowed(url: &tauri::Url) -> bool {
    match url.scheme() {
        "about" | "blob" | "data" => true,
        "https" => url.host_str().is_some_and(|host| {
            ["whatsapp.com", "whatsapp.net"]
                .iter()
                .any(|root| host == *root || host.ends_with(&format!(".{root}")))
        }),
        _ => false,
    }
}

pub async fn load_accounts(pool: &SqlitePool) -> Result<Vec<Account>, sqlx::Error> {
    Ok(crate::db::load_setting(pool, ACCOUNTS_KEY)
        .await?
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

pub async fn save_accounts(pool: &SqlitePool, accounts: &[Account]) -> Result<(), sqlx::Error> {
    let json = serde_json::to_string(accounts).unwrap_or_else(|_| "[]".to_string());
    crate::db::save_setting(pool, ACCOUNTS_KEY, &json).await
}

pub fn label(id: &str) -> String {
    format!("{LABEL_PREFIX}{id}")
}

/// The folder holding every account's login (Windows and Linux).
pub fn data_root(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("whatsapp"))
}

/// Open (or show) an account's window. Hidden windows keep loading, so their
/// unread count stays current.
pub fn open_window(app: &AppHandle, account: &Account, visible: bool) -> tauri::Result<()> {
    let label = label(&account.id);
    if let Some(window) = app.get_webview_window(&label) {
        if visible {
            window.show()?;
            window.unminimize()?;
            window.set_focus()?;
        }
        return Ok(());
    }
    let url: tauri::Url = URL.parse().expect("valid WhatsApp URL");
    let id = account.id.clone();
    let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .title(format!("WhatsApp: {}", account.name))
        .inner_size(1100.0, 780.0)
        .visible(visible)
        .on_navigation(allowed)
        .on_document_title_changed(move |window, title| {
            let app = window.app_handle();
            let count = unread_from_title(&title);
            let changed = app
                .try_state::<Unread>()
                .and_then(|u| {
                    u.0.lock()
                        .ok()
                        .map(|mut m| m.insert(id.clone(), count) != Some(count))
                })
                .unwrap_or(false);
            if changed {
                let _ = app.emit(UNREAD_EVENT, ());
            }
        });
    // WKWebView ignores a data directory, so macOS (14+) separates by data store.
    if let Some(root) = data_root(app) {
        builder = builder.data_directory(root.join(&account.id));
    }
    #[cfg(target_os = "macos")]
    if let Some(bytes) = store_id(&account.id) {
        builder = builder.data_store_identifier(bytes);
    }
    builder.build()?;
    Ok(())
}

/// Close every WhatsApp window (module turned off).
pub fn close_all(app: &AppHandle) {
    for (label, window) in app.webview_windows() {
        if label.starts_with(LABEL_PREFIX) {
            let _ = window.destroy();
        }
    }
    if let Some(unread) = app.try_state::<Unread>() {
        if let Ok(mut map) = unread.0.lock() {
            map.clear();
        }
    }
}

/// Load every account in a hidden window so counts arrive without opening it.
pub fn start(app: &AppHandle, accounts: &[Account]) {
    for account in accounts {
        let _ = open_window(app, account, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_unread_count_from_the_title() {
        assert_eq!(unread_from_title("(3) WhatsApp"), 3);
        assert_eq!(unread_from_title("(99+) WhatsApp"), 99);
        assert_eq!(unread_from_title("WhatsApp"), 0);
        assert_eq!(unread_from_title("(new) WhatsApp"), 0);
    }

    #[test]
    fn only_whatsapp_hosts_are_navigable() {
        let ok = |u: &str| allowed(&u.parse().unwrap());
        assert!(ok("https://web.whatsapp.com/"));
        assert!(ok("https://static.whatsapp.net/a"));
        assert!(ok("about:blank"));
        assert!(!ok("http://web.whatsapp.com/"));
        assert!(!ok("https://whatsapp.com.example.org/"));
        assert!(!ok("https://notwhatsapp.com/"));
    }

    #[test]
    fn ids_round_trip_to_store_bytes() {
        let id = new_id().unwrap();
        assert_eq!(id.len(), 32);
        assert!(store_id(&id).is_some());
        assert!(store_id("../x").is_none());
    }

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(clean_name("  Work "), Some("Work".to_string()));
        assert_eq!(clean_name("   "), None);
        assert_eq!(clean_name(&"x".repeat(41)), None);
    }
}
