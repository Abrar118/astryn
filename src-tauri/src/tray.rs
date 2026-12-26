//! The tray icon, and with it "closing the window keeps Astryn running": syncs
//! and notifications go on, the tray brings the window back or really quits.
//!
//! The two always go together: the window is only hidden while there is a tray
//! icon to bring it back. On Linux the tray depends on the desktop (plain GNOME
//! shows none), so there it starts off.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};

use sqlx::SqlitePool;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Window};
use tauri_plugin_notification::NotificationExt;

use crate::commands::{AppState, CmdError};
use crate::db;

const TRAY_ID: &str = "main";
const KEEP_RUNNING_KEY: &str = "keep_running_when_closed";
const TOLD_KEY: &str = "keep_running_told";

/// Whether the tray icon is up, so closing the main window only hides it.
#[derive(Default)]
pub struct Tray(AtomicBool);

pub async fn load_keep_running(pool: &SqlitePool) -> Result<bool, sqlx::Error> {
    Ok(match db::load_setting(pool, KEEP_RUNNING_KEY).await? {
        Some(value) => value == "true",
        None => cfg!(not(target_os = "linux")),
    })
}

/// Bring the main window back from the tray, minimized or hidden.
pub fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Add or remove the icon. Main thread only. Returns whether there is one now.
pub fn apply(app: &AppHandle, on: bool) -> bool {
    // Linux loads its tray library on first use and panics when it is missing.
    let up = on
        && (app.tray_by_id(TRAY_ID).is_some()
            || catch_unwind(AssertUnwindSafe(|| build(app))).is_ok_and(|built| built.is_ok()));
    if !on {
        app.remove_tray_by_id(TRAY_ID);
    }
    app.state::<Tray>().0.store(up, Ordering::SeqCst);
    up
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Astryn", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Astryn", true, None::<&str>)?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Astryn")
        .menu(&Menu::with_items(app, &[&open, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// The main window's close button. Returns whether the window was kept (hidden).
pub fn keep_running(window: &Window) -> bool {
    let app = window.app_handle();
    if !app.state::<Tray>().0.load(Ordering::SeqCst) || window.hide().is_err() {
        return false;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move { tell_once(&app).await });
    true
}

/// Say it the first time only: a window that closes but keeps running is a surprise once.
async fn tell_once(app: &AppHandle) {
    let pool = &app.state::<AppState>().pool;
    if !matches!(db::load_setting(pool, TOLD_KEY).await, Ok(None)) {
        return;
    }
    if db::save_setting(pool, TOLD_KEY, "true").await.is_ok() {
        let _ = app
            .notification()
            .builder()
            .title("Astryn is still running")
            .body("It keeps syncing and notifying you. Open or quit it from its tray icon, or change this in Settings, Appearance.")
            .show();
    }
}

#[tauri::command]
pub async fn get_keep_running(app: AppHandle) -> Result<bool, CmdError> {
    load_keep_running(&app.state::<AppState>().pool)
        .await
        .map_err(|_| CmdError::Internal)
}

/// Returns the setting as it now is: still off when this desktop has no tray.
#[tauri::command]
pub async fn set_keep_running(app: AppHandle, on: bool) -> Result<bool, CmdError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(apply(&handle, on));
    })
    .map_err(|_| CmdError::Internal)?;
    let up = rx.await.map_err(|_| CmdError::Internal)?;
    db::save_setting(
        &app.state::<AppState>().pool,
        KEEP_RUNNING_KEY,
        &up.to_string(),
    )
    .await
    .map_err(|_| CmdError::Internal)?;
    Ok(up)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn keeps_running_by_default_except_on_linux_and_remembers_the_choice() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        assert_eq!(
            load_keep_running(&pool).await.unwrap(),
            cfg!(not(target_os = "linux"))
        );
        for on in [false, true] {
            db::save_setting(&pool, KEEP_RUNNING_KEY, &on.to_string())
                .await
                .unwrap();
            assert_eq!(load_keep_running(&pool).await.unwrap(), on);
        }
    }
}
