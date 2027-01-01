//! Tauri commands for phone companion settings, pairing, and paired devices.
//! Owned by the `Llm` module; every command checks `state.require(ModuleId::Llm)?`.

use std::time::Instant;

use serde::Serialize;
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, State};

use super::{AppState, CmdError};
use crate::assistant::engine as assistant_engine;
use crate::phone::{events, guard, server, store, tailscale};

pub const PHONE_CHANGED_EVENT: &str = "phone-changed";
const PAIRING_EXPIRES_IN_SECONDS: u64 = 300;
const INVALID_HOST_MSG: &str = "Enter this PC's full Tailscale name, like my-pc.tail1234.ts.net.";

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneStatus {
    pub enabled: bool,
    pub host: String,
    pub running: bool,
    pub problem: Option<&'static str>,
    pub command: String,
    pub url: Option<String>,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PairingCode {
    pub code: String,
    pub expires_in_seconds: u64,
}

#[tauri::command]
pub async fn get_tailscale_status(
    state: State<'_, AppState>,
) -> Result<tailscale::Tailscale, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    tailscale::status().await.map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn set_tailscale_serve(
    state: State<'_, AppState>,
    on: bool,
) -> Result<tailscale::Tailscale, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    tailscale::set_serve(on).await.map_err(CmdError::Assistant)
}

fn tailscale_command() -> String {
    format!("tailscale serve --bg {}", server::DEFAULT_PORT)
}

/// Trim, lowercase, strip a single leading `https://` and a single trailing `/`,
/// then validate with `guard::valid_host`.
pub fn clean_host(raw: &str) -> Result<String, CmdError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let without_scheme = trimmed.strip_prefix("https://").unwrap_or(&trimmed);
    let cleaned = without_scheme.strip_suffix('/').unwrap_or(without_scheme);
    if guard::valid_host(cleaned) {
        Ok(cleaned.to_string())
    } else {
        Err(CmdError::Assistant(INVALID_HOST_MSG.to_string()))
    }
}

pub fn compute_status(
    settings: &server::PhoneSettings,
    assistant_on: bool,
    srv: &server::ServerStatus,
) -> PhoneStatus {
    let problem = if !settings.enabled {
        None
    } else if !assistant_on {
        Some("assistant_off")
    } else if !guard::valid_host(&settings.host) {
        Some("no_host")
    } else if srv.port_in_use {
        Some("port_in_use")
    } else {
        None
    };
    let url = if srv.listening {
        srv.host.as_deref().map(|h| format!("https://{h}"))
    } else if guard::valid_host(&settings.host) {
        Some(format!("https://{}", settings.host))
    } else {
        None
    };
    PhoneStatus {
        enabled: settings.enabled,
        host: settings.host.clone(),
        running: srv.listening,
        problem,
        command: tailscale_command(),
        url,
    }
}

pub async fn get_phone_status_logic(state: &AppState) -> Result<PhoneStatus, CmdError> {
    let settings = server::load_settings(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let assistant_on = assistant_engine::load_settings(&state.pool)
        .await
        .map_err(CmdError::Assistant)?
        .enabled;
    let srv = state.phone.status();
    Ok(compute_status(&settings, assistant_on, &srv))
}

/// Validates and saves phone settings. Returns `true` when the host changed
/// (all paired sessions and push rows are wiped atomically, and live streams are closed).
pub async fn set_phone_access_logic(
    pool: &SqlitePool,
    enabled: bool,
    host: &str,
) -> Result<bool, CmdError> {
    let next_host = if !enabled && host.trim().is_empty() {
        String::new()
    } else {
        clean_host(host)?
    };
    let before = server::load_settings(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let host_changed = before.host != next_host;

    let mut tx = pool.begin().await.map_err(|_| CmdError::Internal)?;
    for (key, value) in [
        (
            server::PHONE_ENABLED_KEY,
            if enabled { "true" } else { "false" },
        ),
        (server::PHONE_HOST_KEY, next_host.as_str()),
    ] {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&mut *tx)
        .await
        .map_err(|_| CmdError::Internal)?;
    }
    if host_changed {
        sqlx::query("DELETE FROM phone_push")
            .execute(&mut *tx)
            .await
            .map_err(|_| CmdError::Internal)?;
        sqlx::query("DELETE FROM phone_sessions")
            .execute(&mut *tx)
            .await
            .map_err(|_| CmdError::Internal)?;
    }
    tx.commit().await.map_err(|_| CmdError::Internal)?;

    if host_changed {
        events::notify_all_sessions_removed(pool);
    }
    Ok(host_changed)
}

pub fn start_phone_pairing_logic(srv: &server::PhoneServer) -> Result<PairingCode, CmdError> {
    if !srv.status().listening {
        return Err(CmdError::Assistant(
            "Phone access isn't running.".to_string(),
        ));
    }
    let code = srv
        .pairing
        .start(Instant::now())
        .ok_or(CmdError::Internal)?;
    Ok(PairingCode {
        code,
        expires_in_seconds: PAIRING_EXPIRES_IN_SECONDS,
    })
}

#[tauri::command]
pub async fn get_phone_status(state: State<'_, AppState>) -> Result<PhoneStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    get_phone_status_logic(&state).await
}

#[tauri::command]
pub async fn set_phone_access(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    host: String,
) -> Result<PhoneStatus, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let host_changed = set_phone_access_logic(&state.pool, enabled, &host).await?;
    if !enabled || host_changed {
        state.phone.pairing.cancel();
    }
    if host_changed {
        let _ = app.emit(PHONE_CHANGED_EVENT, ());
    }
    state.phone.apply(&app).await;
    get_phone_status_logic(&state).await
}

#[tauri::command]
pub fn start_phone_pairing(state: State<'_, AppState>) -> Result<PairingCode, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    start_phone_pairing_logic(&state.phone)
}

#[tauri::command]
pub fn cancel_phone_pairing(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    state.phone.pairing.cancel();
    Ok(())
}

#[tauri::command]
pub async fn list_phones(state: State<'_, AppState>) -> Result<Vec<store::PhoneRow>, CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::list(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn remove_phone(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    let removed = store::remove(&state.pool, id)
        .await
        .map_err(|_| CmdError::Internal)?;
    if removed {
        let _ = app.emit(PHONE_CHANGED_EVENT, ());
    }
    Ok(())
}

#[tauri::command]
pub async fn remove_all_phones(app: AppHandle, state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Llm)?;
    store::remove_all(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let _ = app.emit(PHONE_CHANGED_EVENT, ());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_state;
    use crate::modules::ModuleId;

    #[test]
    fn clean_host_trims_lowercases_strips_https_and_one_trailing_slash() {
        assert_eq!(
            clean_host("  My-PC.Tail1234.TS.NET  ").unwrap(),
            "my-pc.tail1234.ts.net"
        );
        assert_eq!(
            clean_host("https://my-pc.tail1234.ts.net/").unwrap(),
            "my-pc.tail1234.ts.net"
        );
        assert_eq!(
            clean_host("  HTTPS://PC.Tail99.ts.net/ ").unwrap(),
            "pc.tail99.ts.net"
        );
        assert_eq!(clean_host("a.ts.net").unwrap(), "a.ts.net");
    }

    #[test]
    fn clean_host_refuses_invalid_hosts() {
        for bad in [
            "",
            "   ",
            "http://my-pc.tail1234.ts.net",
            "https://my-pc.tail1234.ts.net:443",
            "https://my-pc.tail1234.ts.net/path",
            "https://my-pc.tail1234.ts.net//",
            "https:// my-pc.tail1234.ts.net",
            "evil.com",
            "my-pc.ts.net.evil.com",
            "ts.net",
            ".ts.net",
        ] {
            assert!(
                matches!(clean_host(bad), Err(CmdError::Assistant(ref msg)) if msg == INVALID_HOST_MSG),
                "expected invalid-host message for {bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn changing_host_removes_sessions_and_same_host_keeps_them() {
        let (_d, state) = test_state(&[ModuleId::Llm]).await;
        let now = "2026-12-30T10:00:00Z";

        assert!(
            set_phone_access_logic(&state.pool, true, "pc1.tail1234.ts.net")
                .await
                .unwrap()
        );
        let sid = store::create(&state.pool, &store::hash("tok1"), "Phone 1", now)
            .await
            .unwrap();
        store::set_push(&state.pool, sid, "https://web.push.apple.com/1")
            .await
            .unwrap();

        // Same host after cleaning keeps existing sessions and push rows.
        assert!(
            !set_phone_access_logic(&state.pool, true, "  HTTPS://PC1.tail1234.ts.net/ ")
                .await
                .unwrap()
        );
        assert_eq!(store::list(&state.pool).await.unwrap().len(), 1);
        assert_eq!(store::list_push(&state.pool).await.unwrap().len(), 1);

        // Turning off with the same host also keeps sessions.
        assert!(
            !set_phone_access_logic(&state.pool, false, "pc1.tail1234.ts.net")
                .await
                .unwrap()
        );
        assert_eq!(store::list(&state.pool).await.unwrap().len(), 1);

        // Changing host wipes all sessions and push rows.
        assert!(
            set_phone_access_logic(&state.pool, true, "pc2.tail1234.ts.net")
                .await
                .unwrap()
        );
        assert!(store::list(&state.pool).await.unwrap().is_empty());
        assert!(store::list_push(&state.pool).await.unwrap().is_empty());

        // Enabling with an empty host is refused without wiping settings.
        let sid2 = store::create(&state.pool, &store::hash("tok2"), "Phone 2", now)
            .await
            .unwrap();
        assert!(matches!(
            set_phone_access_logic(&state.pool, true, "  ").await,
            Err(CmdError::Assistant(ref msg)) if msg == INVALID_HOST_MSG
        ));
        assert_eq!(store::list(&state.pool).await.unwrap().len(), 1);
        assert_eq!(store::list(&state.pool).await.unwrap()[0].id, sid2);

        // Disabling with an empty host clears host and removes sessions.
        assert!(set_phone_access_logic(&state.pool, false, "")
            .await
            .unwrap());
        assert!(store::list(&state.pool).await.unwrap().is_empty());
        let saved = server::load_settings(&state.pool).await.unwrap();
        assert!(!saved.enabled);
        assert!(saved.host.is_empty());
    }

    #[test]
    fn pairing_is_refused_while_not_running() {
        let srv = server::PhoneServer::default();
        assert!(!srv.status().listening);
        assert!(start_phone_pairing_logic(&srv).is_err());
    }

    #[test]
    fn status_reports_each_problem() {
        let host = "my-pc.tail1234.ts.net".to_string();

        // Disabled: no problem.
        let off = compute_status(
            &server::PhoneSettings {
                enabled: false,
                host: String::new(),
            },
            false,
            &server::ServerStatus::default(),
        );
        assert_eq!(off.problem, None);
        assert!(!off.running);
        assert_eq!(off.command, "tailscale serve --bg 47822");
        assert_eq!(off.url, None);

        // Enabled + assistant off.
        let assistant_off = compute_status(
            &server::PhoneSettings {
                enabled: true,
                host: host.clone(),
            },
            false,
            &server::ServerStatus::default(),
        );
        assert_eq!(assistant_off.problem, Some("assistant_off"));
        assert!(!assistant_off.running);

        // Enabled + assistant on + missing/invalid host.
        let no_host = compute_status(
            &server::PhoneSettings {
                enabled: true,
                host: String::new(),
            },
            true,
            &server::ServerStatus::default(),
        );
        assert_eq!(no_host.problem, Some("no_host"));
        assert_eq!(no_host.url, None);

        // Enabled + assistant on + valid host + port in use.
        let port_in_use = compute_status(
            &server::PhoneSettings {
                enabled: true,
                host: host.clone(),
            },
            true,
            &server::ServerStatus {
                listening: false,
                port_in_use: true,
                host: Some(host.clone()),
            },
        );
        assert_eq!(port_in_use.problem, Some("port_in_use"));
        assert!(!port_in_use.running);

        // Running cleanly.
        let ok = compute_status(
            &server::PhoneSettings {
                enabled: true,
                host: host.clone(),
            },
            true,
            &server::ServerStatus {
                listening: true,
                port_in_use: false,
                host: Some(host.clone()),
            },
        );
        assert_eq!(ok.problem, None);
        assert!(ok.running);
        assert_eq!(ok.url.as_deref(), Some("https://my-pc.tail1234.ts.net"));
    }
}
