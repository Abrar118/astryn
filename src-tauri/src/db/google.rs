//! Google accounts, per-account service assignments, per-account sync state,
//! and the per-account Google Calendar cache.

use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::google::calendar::{ParsedCalendar, ParsedEvent};
use crate::google::{scopes, with_authuser, CLIENT_ID_KEY};
use crate::modules::ModuleId;

pub const CALENDAR_SYNCED_AT_KEY: &str = "google_calendar_synced_at";

pub async fn load_client_id(pool: &SqlitePool) -> Result<Option<String>, sqlx::Error> {
    Ok(crate::db::load_setting(pool, CLIENT_ID_KEY)
        .await?
        .filter(|s| !s.is_empty()))
}

/// One stored Google account with its granted scopes and assigned services.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountRecord {
    pub id: String,
    pub email: Option<String>,
    pub scopes: Vec<String>,
    pub created_at: String,
    pub services: Vec<ModuleId>,
}

/// Minimal account identity for per-account sync loops and joins.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct AccountSummary {
    pub id: String,
    pub email: Option<String>,
}

#[derive(sqlx::FromRow)]
struct AccountRow {
    id: String,
    email: Option<String>,
    scopes: String,
    created_at: String,
}

fn parse_scopes(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(str::to_string).collect()
}

/// Sort assigned services in canonical `scopes::all_google_modules()` order.
fn sort_services(raw: Vec<String>) -> Vec<ModuleId> {
    let parsed: Vec<ModuleId> = raw
        .iter()
        .filter_map(|s| scopes::parse_module_key(s))
        .collect();
    scopes::all_google_modules()
        .into_iter()
        .filter(|m| parsed.contains(m))
        .collect()
}

pub async fn list_accounts(pool: &SqlitePool) -> Result<Vec<AccountRecord>, sqlx::Error> {
    let rows: Vec<AccountRow> = sqlx::query_as(
        "SELECT id, email, scopes, created_at FROM google_accounts ORDER BY created_at, id",
    )
    .fetch_all(pool)
    .await?;
    let svc_rows: Vec<(String, String)> =
        sqlx::query_as("SELECT account_id, module FROM google_account_services")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let svcs = svc_rows
                .iter()
                .filter(|(aid, _)| aid == &r.id)
                .map(|(_, m)| m.clone())
                .collect();
            AccountRecord {
                id: r.id,
                email: r.email.filter(|e| !e.is_empty()),
                scopes: parse_scopes(&r.scopes),
                created_at: r.created_at,
                services: sort_services(svcs),
            }
        })
        .collect())
}

pub async fn load_account(
    pool: &SqlitePool,
    account_id: &str,
) -> Result<Option<AccountRecord>, sqlx::Error> {
    let row: Option<AccountRow> =
        sqlx::query_as("SELECT id, email, scopes, created_at FROM google_accounts WHERE id = ?1")
            .bind(account_id)
            .fetch_optional(pool)
            .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let svcs: Vec<String> =
        sqlx::query_scalar("SELECT module FROM google_account_services WHERE account_id = ?1")
            .bind(account_id)
            .fetch_all(pool)
            .await?;
    Ok(Some(AccountRecord {
        id: r.id,
        email: r.email.filter(|e| !e.is_empty()),
        scopes: parse_scopes(&r.scopes),
        created_at: r.created_at,
        services: sort_services(svcs),
    }))
}

/// Every Google account currently assigned to `module`, in creation order.
pub async fn accounts_for_service(
    pool: &SqlitePool,
    module: ModuleId,
) -> Result<Vec<AccountSummary>, sqlx::Error> {
    let Some(key) = scopes::module_key(module) else {
        return Ok(Vec::new());
    };
    sqlx::query_as(
        "SELECT a.id, NULLIF(a.email, '') AS email
         FROM google_accounts a
         JOIN google_account_services s ON s.account_id = a.id
         WHERE s.module = ?1
         ORDER BY a.created_at, a.id",
    )
    .bind(key)
    .fetch_all(pool)
    .await
}

/// Insert a new account or update an existing one's email and scopes.
pub async fn upsert_account(
    pool: &SqlitePool,
    id: &str,
    email: Option<&str>,
    scopes: &[String],
    created_at: &str,
) -> Result<(), sqlx::Error> {
    let email = email.filter(|e| !e.is_empty());
    sqlx::query(
        "INSERT INTO google_accounts (id, email, scopes, created_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET
           email = COALESCE(excluded.email, google_accounts.email),
           scopes = excluded.scopes",
    )
    .bind(id)
    .bind(email)
    .bind(scopes.join(" "))
    .bind(created_at)
    .execute(pool)
    .await?;
    Ok(())
}

/// Assign `module` to `account_id`. Single-account services (Chat, Tasks) are
/// atomically moved away from any previous owner.
pub async fn assign_service(
    pool: &SqlitePool,
    account_id: &str,
    module: ModuleId,
) -> Result<(), sqlx::Error> {
    let Some(key) = scopes::module_key(module) else {
        return Ok(());
    };
    let mut tx = pool.begin().await?;
    if scopes::is_single_account(module) {
        sqlx::query("DELETE FROM google_account_services WHERE module = ?1")
            .bind(key)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(
        "INSERT INTO google_account_services (account_id, module) VALUES (?1, ?2)
         ON CONFLICT(account_id, module) DO NOTHING",
    )
    .bind(account_id)
    .bind(key)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

pub async fn unassign_service(
    pool: &SqlitePool,
    account_id: &str,
    module: ModuleId,
) -> Result<(), sqlx::Error> {
    let Some(key) = scopes::module_key(module) else {
        return Ok(());
    };
    sqlx::query("DELETE FROM google_account_services WHERE account_id = ?1 AND module = ?2")
        .bind(account_id)
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

/// Delete one account, its service assignments, and its per-account sync keys.
pub async fn delete_account(pool: &SqlitePool, account_id: &str) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM google_account_sync WHERE account_id = ?1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_account_services WHERE account_id = ?1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_accounts WHERE id = ?1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

// ---- Per-account sync state -----------------------------------------------

pub async fn load_sync_value(
    pool: &SqlitePool,
    account_id: &str,
    key: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT value FROM google_account_sync WHERE account_id = ?1 AND key = ?2")
        .bind(account_id)
        .bind(key)
        .fetch_optional(pool)
        .await
}

pub async fn save_sync_value(
    pool: &SqlitePool,
    account_id: &str,
    key: &str,
    value: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO google_account_sync (account_id, key, value) VALUES (?1, ?2, ?3)
         ON CONFLICT(account_id, key) DO UPDATE SET value = excluded.value",
    )
    .bind(account_id)
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn save_sync_value_tx(
    tx: &mut Transaction<'_, Sqlite>,
    account_id: &str,
    key: &str,
    value: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO google_account_sync (account_id, key, value) VALUES (?1, ?2, ?3)
         ON CONFLICT(account_id, key) DO UPDATE SET value = excluded.value",
    )
    .bind(account_id)
    .bind(key)
    .bind(value)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn latest_sync_value(
    pool: &SqlitePool,
    key: &str,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT MAX(value) FROM google_account_sync WHERE key = ?1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(row.and_then(|r| r.0))
}

// ---- Calendar cache -------------------------------------------------------

/// Drop every cached Google Calendar row, chosen calendars and sync times across all accounts.
pub async fn wipe_calendar_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM google_events")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_calendars")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_account_sync WHERE key = ?1")
        .bind(CALENDAR_SYNCED_AT_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Drop one account's cached calendars, events and calendar sync time.
pub async fn wipe_calendar_cache_for_account(
    pool: &SqlitePool,
    account_id: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM google_events WHERE account_id = ?1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_calendars WHERE account_id = ?1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_account_sync WHERE account_id = ?1 AND key = ?2")
        .bind(account_id)
        .bind(CALENDAR_SYNCED_AT_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[derive(Debug, serde::Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CalendarRow {
    pub account_id: String,
    pub account_email: Option<String>,
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub is_primary: bool,
    pub access_role: Option<String>,
    pub selected: bool,
}

pub async fn list_calendars(pool: &SqlitePool) -> Result<Vec<CalendarRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.account_id, NULLIF(a.email, '') AS account_email, c.id, c.name, c.color,
                c.is_primary, c.access_role, c.selected
         FROM google_calendars c
         LEFT JOIN google_accounts a ON a.id = c.account_id
         ORDER BY a.created_at, c.account_id, c.is_primary DESC, c.name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await
}

/// Store the calendars Google lists for `account_id`. A new calendar starts
/// selected only when it is the primary; an existing one keeps the user's
/// choice and sync state. Calendars Google no longer lists for this account
/// are dropped with their events. Other accounts are untouched.
pub async fn upsert_calendars(
    pool: &SqlitePool,
    account_id: &str,
    calendars: &[ParsedCalendar],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for c in calendars {
        sqlx::query(
            "INSERT INTO google_calendars
               (account_id, id, name, color, is_primary, access_role, selected)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5)
             ON CONFLICT(account_id, id) DO UPDATE SET
               name = excluded.name, color = excluded.color,
               is_primary = excluded.is_primary, access_role = excluded.access_role",
        )
        .bind(account_id)
        .bind(&c.id)
        .bind(&c.name)
        .bind(&c.color)
        .bind(c.primary)
        .bind(&c.access_role)
        .execute(&mut *tx)
        .await?;
    }
    let listed: Vec<&str> = calendars.iter().map(|c| c.id.as_str()).collect();
    let existing: Vec<String> =
        sqlx::query_scalar("SELECT id FROM google_calendars WHERE account_id = ?1")
            .bind(account_id)
            .fetch_all(&mut *tx)
            .await?;
    for id in existing.iter().filter(|id| !listed.contains(&id.as_str())) {
        sqlx::query("DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2")
            .bind(account_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM google_calendars WHERE account_id = ?1 AND id = ?2")
            .bind(account_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Make exactly `ids` the shown calendars for `account_id`. Other accounts'
/// selections are untouched. A deselected calendar loses its cached events and
/// sync token, so selecting it again reads afresh.
pub async fn set_selected(
    pool: &SqlitePool,
    account_id: &str,
    ids: &[String],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let all: Vec<String> =
        sqlx::query_scalar("SELECT id FROM google_calendars WHERE account_id = ?1")
            .bind(account_id)
            .fetch_all(&mut *tx)
            .await?;
    for id in all {
        if ids.contains(&id) {
            sqlx::query(
                "UPDATE google_calendars SET selected = 1 WHERE account_id = ?1 AND id = ?2",
            )
            .bind(account_id)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                "UPDATE google_calendars SET selected = 0, sync_token = NULL, full_synced_at = NULL
                 WHERE account_id = ?1 AND id = ?2",
            )
            .bind(account_id)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2")
                .bind(account_id)
                .bind(&id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await
}

#[derive(Debug, sqlx::FromRow, PartialEq)]
pub struct SyncState {
    pub id: String,
    pub sync_token: Option<String>,
    pub full_synced_at: Option<String>,
}

pub async fn selected_sync_states(
    pool: &SqlitePool,
    account_id: &str,
) -> Result<Vec<SyncState>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, sync_token, full_synced_at FROM google_calendars
         WHERE account_id = ?1 AND selected = 1 ORDER BY id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

async fn upsert_event(
    tx: &mut Transaction<'_, Sqlite>,
    account_id: &str,
    calendar_id: &str,
    e: &ParsedEvent,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO google_events (account_id, calendar_id, id, title, description, location,
           html_link, meet_link, all_day, start_at, end_at, start_day, end_day, attendee_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
         ON CONFLICT(account_id, calendar_id, id) DO UPDATE SET
           title = excluded.title, description = excluded.description,
           location = excluded.location, html_link = excluded.html_link,
           meet_link = excluded.meet_link, all_day = excluded.all_day,
           start_at = excluded.start_at, end_at = excluded.end_at,
           start_day = excluded.start_day, end_day = excluded.end_day,
           attendee_count = excluded.attendee_count",
    )
    .bind(account_id)
    .bind(calendar_id)
    .bind(&e.id)
    .bind(&e.title)
    .bind(&e.description)
    .bind(&e.location)
    .bind(&e.html_link)
    .bind(&e.meet_link)
    .bind(e.all_day)
    .bind(&e.start_at)
    .bind(&e.end_at)
    .bind(&e.start_day)
    .bind(&e.end_day)
    .bind(e.attendee_count)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// After a full read: one account's calendar's events become exactly `events`.
pub async fn replace_events(
    pool: &SqlitePool,
    account_id: &str,
    calendar_id: &str,
    events: &[ParsedEvent],
    sync_token: Option<&str>,
    now: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2")
        .bind(account_id)
        .bind(calendar_id)
        .execute(&mut *tx)
        .await?;
    for e in events {
        upsert_event(&mut tx, account_id, calendar_id, e).await?;
    }
    sqlx::query(
        "UPDATE google_calendars SET sync_token = ?3, full_synced_at = ?4
         WHERE account_id = ?1 AND id = ?2",
    )
    .bind(account_id)
    .bind(calendar_id)
    .bind(sync_token)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// After an incremental read: apply changes for one account's calendar, drop
/// events that ended before the window, and keep the new token.
pub async fn apply_changes(
    pool: &SqlitePool,
    account_id: &str,
    calendar_id: &str,
    upserts: &[ParsedEvent],
    deletes: &[String],
    sync_token: Option<&str>,
    first_day: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for id in deletes {
        sqlx::query(
            "DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2 AND id = ?3",
        )
        .bind(account_id)
        .bind(calendar_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    for e in upserts {
        upsert_event(&mut tx, account_id, calendar_id, e).await?;
    }
    sqlx::query(
        "DELETE FROM google_events WHERE account_id = ?1 AND calendar_id = ?2 AND end_day < ?3",
    )
    .bind(account_id)
    .bind(calendar_id)
    .bind(first_day)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE google_calendars SET sync_token = ?3 WHERE account_id = ?1 AND id = ?2")
        .bind(account_id)
        .bind(calendar_id)
        .bind(sync_token)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// A cached event with its owning account and calendar metadata (`GoogleEvent` in TS).
#[derive(Debug, serde::Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EventRow {
    pub account_id: String,
    pub account_email: Option<String>,
    pub id: String,
    pub calendar_id: String,
    pub calendar_name: String,
    pub calendar_color: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub html_link: Option<String>,
    pub meet_link: Option<String>,
    pub all_day: bool,
    pub start_at: String,
    pub end_at: String,
    pub start_day: String,
    pub end_day: String,
    pub attendee_count: i64,
}

/// Events of the shown calendars across all accounts touching `[start, end)`
/// (Dhaka days). `html_link` and `meet_link` carry `authuser=<email>`.
pub async fn list_events(
    pool: &SqlitePool,
    start: &str,
    end: &str,
) -> Result<Vec<EventRow>, sqlx::Error> {
    let mut rows: Vec<EventRow> = sqlx::query_as(
        "SELECT e.account_id, NULLIF(a.email, '') AS account_email,
                e.id, e.calendar_id, c.name AS calendar_name, c.color AS calendar_color,
                e.title, e.description, e.location, e.html_link, e.meet_link, e.all_day,
                e.start_at, e.end_at, e.start_day, e.end_day, e.attendee_count
         FROM google_events e
         JOIN google_calendars c ON c.account_id = e.account_id AND c.id = e.calendar_id
         LEFT JOIN google_accounts a ON a.id = e.account_id
         WHERE c.selected = 1 AND e.start_day < ?2 AND e.end_day >= ?1
         ORDER BY e.start_day, e.all_day DESC, e.start_at, e.title, e.account_id",
    )
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await?;
    for r in &mut rows {
        let email = r.account_email.as_deref();
        if let Some(link) = r.html_link.take() {
            r.html_link = Some(with_authuser(&link, email));
        }
        if let Some(link) = r.meet_link.take() {
            r.meet_link = Some(with_authuser(&link, email));
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    async fn seed_account(pool: &SqlitePool, id: &str, email: &str) {
        upsert_account(
            pool,
            id,
            Some(email),
            &["openid".into()],
            "2026-12-01T00:00:00Z",
        )
        .await
        .unwrap();
    }

    fn cal(id: &str, primary: bool) -> ParsedCalendar {
        ParsedCalendar {
            id: id.into(),
            name: id.into(),
            color: Some("#112233".into()),
            primary,
            access_role: Some("owner".into()),
        }
    }

    fn ev(id: &str, start: &str, end: &str) -> ParsedEvent {
        ParsedEvent {
            id: id.into(),
            title: id.into(),
            description: None,
            location: None,
            html_link: Some(format!("https://www.google.com/calendar/event?eid={id}")),
            meet_link: None,
            all_day: true,
            start_at: start.into(),
            end_at: end.into(),
            start_day: start.into(),
            end_day: end.into(),
            attendee_count: 0,
        }
    }

    #[tokio::test]
    async fn migration_creates_the_tables_on_a_temp_db() {
        let (_d, pool) = pool().await;
        assert!(list_accounts(&pool).await.unwrap().is_empty());
        assert!(list_calendars(&pool).await.unwrap().is_empty());
        assert!(list_events(&pool, "2026-01-01", "2027-01-01")
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn two_accounts_with_the_same_calendar_id_and_event_id_stay_separate() {
        let (_d, pool) = pool().await;
        seed_account(&pool, "acct1", "work@corp.example").await;
        seed_account(&pool, "acct2", "home@gmail.example").await;

        let mut c1 = cal("shared@group.calendar.google.com", true);
        c1.name = "Team (Work)".into();
        let mut c2 = cal("shared@group.calendar.google.com", true);
        c2.name = "Team (Home)".into();
        upsert_calendars(&pool, "acct1", &[c1]).await.unwrap();
        upsert_calendars(&pool, "acct2", &[c2]).await.unwrap();

        let mut e1 = ev("ev1", "2026-12-07", "2026-12-07");
        e1.title = "Work copy".into();
        let mut e2 = ev("ev1", "2026-12-07", "2026-12-07");
        e2.title = "Home copy".into();
        replace_events(
            &pool,
            "acct1",
            "shared@group.calendar.google.com",
            &[e1],
            Some("tok1"),
            "n1",
        )
        .await
        .unwrap();
        replace_events(
            &pool,
            "acct2",
            "shared@group.calendar.google.com",
            &[e2],
            Some("tok2"),
            "n2",
        )
        .await
        .unwrap();

        let cals = list_calendars(&pool).await.unwrap();
        assert_eq!(cals.len(), 2);
        assert_eq!(cals[0].account_id, "acct1");
        assert_eq!(cals[0].account_email.as_deref(), Some("work@corp.example"));
        assert_eq!(cals[1].account_id, "acct2");
        assert_eq!(cals[1].account_email.as_deref(), Some("home@gmail.example"));

        let events = list_events(&pool, "2026-12-01", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(events.len(), 2);
        let work = events.iter().find(|e| e.account_id == "acct1").unwrap();
        let home = events.iter().find(|e| e.account_id == "acct2").unwrap();
        assert_eq!(work.title, "Work copy");
        assert_eq!(work.account_email.as_deref(), Some("work@corp.example"));
        assert_eq!(
            work.html_link.as_deref(),
            Some("https://www.google.com/calendar/event?eid=ev1&authuser=work%40corp.example")
        );
        assert_eq!(home.title, "Home copy");
        assert_eq!(
            home.html_link.as_deref(),
            Some("https://www.google.com/calendar/event?eid=ev1&authuser=home%40gmail.example")
        );

        // Deselecting in acct1 leaves acct2 selected and intact.
        set_selected(&pool, "acct1", &[]).await.unwrap();
        let remaining = list_events(&pool, "2026-12-01", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].account_id, "acct2");
    }

    #[tokio::test]
    async fn the_primary_starts_selected_and_a_choice_survives_a_refresh() {
        let (_d, pool) = pool().await;
        seed_account(&pool, "a1", "me@corp.example").await;
        upsert_calendars(&pool, "a1", &[cal("me", true), cal("team", false)])
            .await
            .unwrap();
        let rows = list_calendars(&pool).await.unwrap();
        assert_eq!(rows.iter().filter(|r| r.selected).count(), 1);
        assert!(rows[0].is_primary && rows[0].selected);

        set_selected(&pool, "a1", &["team".to_string()])
            .await
            .unwrap();
        upsert_calendars(&pool, "a1", &[cal("me", true), cal("team", false)])
            .await
            .unwrap();
        let rows = list_calendars(&pool).await.unwrap();
        assert!(!rows[0].selected && rows[1].selected);
    }

    #[tokio::test]
    async fn incremental_changes_upsert_delete_prune_and_store_the_token() {
        let (_d, pool) = pool().await;
        seed_account(&pool, "a1", "me@corp.example").await;
        upsert_calendars(&pool, "a1", &[cal("me", true)])
            .await
            .unwrap();
        replace_events(
            &pool,
            "a1",
            "me",
            &[
                ev("keep", "2026-12-07", "2026-12-07"),
                ev("drop", "2026-12-08", "2026-12-08"),
                ev("old", "2026-10-01", "2026-10-01"),
            ],
            Some("t1"),
            "n",
        )
        .await
        .unwrap();
        let mut moved = ev("keep", "2026-12-09", "2026-12-09");
        moved.title = "renamed".into();
        apply_changes(
            &pool,
            "a1",
            "me",
            &[moved],
            &["drop".to_string()],
            Some("t2"),
            "2026-11-06",
        )
        .await
        .unwrap();
        let rows = list_events(&pool, "2026-01-01", "2027-01-01")
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].title.as_str(), rows[0].start_day.as_str()),
            ("renamed", "2026-12-09")
        );
        let st = selected_sync_states(&pool, "a1").await.unwrap();
        assert_eq!(st[0].sync_token.as_deref(), Some("t2"));
    }

    #[tokio::test]
    async fn single_account_services_move_between_accounts() {
        let (_d, pool) = pool().await;
        seed_account(&pool, "a1", "one@example.com").await;
        seed_account(&pool, "a2", "two@example.com").await;
        assign_service(&pool, "a1", ModuleId::Gmail).await.unwrap();
        assign_service(&pool, "a2", ModuleId::Gmail).await.unwrap();
        assert_eq!(
            accounts_for_service(&pool, ModuleId::Gmail)
                .await
                .unwrap()
                .len(),
            2
        );
        assign_service(&pool, "a1", ModuleId::GoogleChat)
            .await
            .unwrap();
        assign_service(&pool, "a2", ModuleId::GoogleChat)
            .await
            .unwrap();
        let chat = accounts_for_service(&pool, ModuleId::GoogleChat)
            .await
            .unwrap();
        assert_eq!(chat.len(), 1);
        assert_eq!(chat[0].id, "a2");
    }
}
