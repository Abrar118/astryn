//! Google account settings and the Google Calendar cache.

use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::google::calendar::{ParsedCalendar, ParsedEvent};
use crate::google::{CLIENT_ID_KEY, EMAIL_KEY, SCOPES_KEY};

pub const CALENDAR_SYNCED_AT_KEY: &str = "google_calendar_synced_at";

/// The shared account's non-secret state.
#[derive(Debug, Default, PartialEq)]
pub struct Account {
    pub client_id: Option<String>,
    pub email: Option<String>,
    pub scopes: Vec<String>,
}

pub async fn load_account(pool: &SqlitePool) -> Result<Account, sqlx::Error> {
    Ok(Account {
        client_id: crate::db::load_setting(pool, CLIENT_ID_KEY)
            .await?
            .filter(|s| !s.is_empty()),
        email: crate::db::load_setting(pool, EMAIL_KEY)
            .await?
            .filter(|s| !s.is_empty()),
        scopes: crate::db::load_setting(pool, SCOPES_KEY)
            .await?
            .map(|s| s.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default(),
    })
}

pub async fn save_signed_in(
    pool: &SqlitePool,
    email: Option<&str>,
    scopes: &[String],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for (k, v) in [
        (EMAIL_KEY, email.unwrap_or("")),
        (SCOPES_KEY, &scopes.join(" ")),
    ] {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(k)
        .bind(v)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// Forget the signed-in account (email, scopes). The client id stays.
pub async fn clear_signed_in(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2)")
        .bind(EMAIL_KEY)
        .bind(SCOPES_KEY)
        .execute(pool)
        .await?;
    Ok(())
}

/// Drop every cached Google Calendar row, chosen calendars and the sync time.
pub async fn wipe_calendar_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM google_events")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_calendars")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM settings WHERE key = ?1")
        .bind(CALENDAR_SYNCED_AT_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[derive(Debug, serde::Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CalendarRow {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub is_primary: bool,
    pub access_role: Option<String>,
    pub selected: bool,
}

pub async fn list_calendars(pool: &SqlitePool) -> Result<Vec<CalendarRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, color, is_primary, access_role, selected FROM google_calendars
         ORDER BY is_primary DESC, name COLLATE NOCASE",
    )
    .fetch_all(pool)
    .await
}

/// Store the calendars Google lists. A new calendar starts selected only when
/// it is the primary; an existing one keeps the user's choice and sync state.
/// Calendars Google no longer lists are dropped with their events.
pub async fn upsert_calendars(
    pool: &SqlitePool,
    calendars: &[ParsedCalendar],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for c in calendars {
        sqlx::query(
            "INSERT INTO google_calendars (id, name, color, is_primary, access_role, selected)
             VALUES (?1, ?2, ?3, ?4, ?5, ?4)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name, color = excluded.color,
               is_primary = excluded.is_primary, access_role = excluded.access_role",
        )
        .bind(&c.id)
        .bind(&c.name)
        .bind(&c.color)
        .bind(c.primary)
        .bind(&c.access_role)
        .execute(&mut *tx)
        .await?;
    }
    let listed: Vec<&str> = calendars.iter().map(|c| c.id.as_str()).collect();
    let existing: Vec<String> = sqlx::query_scalar("SELECT id FROM google_calendars")
        .fetch_all(&mut *tx)
        .await?;
    for id in existing.iter().filter(|id| !listed.contains(&id.as_str())) {
        sqlx::query("DELETE FROM google_events WHERE calendar_id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM google_calendars WHERE id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Make exactly `ids` the shown calendars. A calendar that stops being shown
/// loses its cached events and sync token, so selecting it again reads afresh.
pub async fn set_selected(pool: &SqlitePool, ids: &[String]) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let all: Vec<String> = sqlx::query_scalar("SELECT id FROM google_calendars")
        .fetch_all(&mut *tx)
        .await?;
    for id in all {
        if ids.contains(&id) {
            sqlx::query("UPDATE google_calendars SET selected = 1 WHERE id = ?1")
                .bind(&id)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "UPDATE google_calendars SET selected = 0, sync_token = NULL, full_synced_at = NULL
                 WHERE id = ?1",
            )
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM google_events WHERE calendar_id = ?1")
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

pub async fn selected_sync_states(pool: &SqlitePool) -> Result<Vec<SyncState>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, sync_token, full_synced_at FROM google_calendars WHERE selected = 1 ORDER BY id",
    )
    .fetch_all(pool)
    .await
}

async fn upsert_event(
    tx: &mut Transaction<'_, Sqlite>,
    calendar_id: &str,
    e: &ParsedEvent,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO google_events (calendar_id, id, title, description, location, html_link,
           meet_link, all_day, start_at, end_at, start_day, end_day, attendee_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(calendar_id, id) DO UPDATE SET
           title = excluded.title, description = excluded.description,
           location = excluded.location, html_link = excluded.html_link,
           meet_link = excluded.meet_link, all_day = excluded.all_day,
           start_at = excluded.start_at, end_at = excluded.end_at,
           start_day = excluded.start_day, end_day = excluded.end_day,
           attendee_count = excluded.attendee_count",
    )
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

/// After a full read: the calendar's events become exactly `events`.
pub async fn replace_events(
    pool: &SqlitePool,
    calendar_id: &str,
    events: &[ParsedEvent],
    sync_token: Option<&str>,
    now: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM google_events WHERE calendar_id = ?1")
        .bind(calendar_id)
        .execute(&mut *tx)
        .await?;
    for e in events {
        upsert_event(&mut tx, calendar_id, e).await?;
    }
    sqlx::query("UPDATE google_calendars SET sync_token = ?2, full_synced_at = ?3 WHERE id = ?1")
        .bind(calendar_id)
        .bind(sync_token)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// After an incremental read: apply changes, drop events that ended before the
/// window, and keep the new token.
pub async fn apply_changes(
    pool: &SqlitePool,
    calendar_id: &str,
    upserts: &[ParsedEvent],
    deletes: &[String],
    sync_token: Option<&str>,
    first_day: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for id in deletes {
        sqlx::query("DELETE FROM google_events WHERE calendar_id = ?1 AND id = ?2")
            .bind(calendar_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    for e in upserts {
        upsert_event(&mut tx, calendar_id, e).await?;
    }
    sqlx::query("DELETE FROM google_events WHERE calendar_id = ?1 AND end_day < ?2")
        .bind(calendar_id)
        .bind(first_day)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE google_calendars SET sync_token = ?2 WHERE id = ?1")
        .bind(calendar_id)
        .bind(sync_token)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// A cached event with its calendar's name and color (`GoogleEvent` in TS).
#[derive(Debug, serde::Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EventRow {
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

/// Events of the shown calendars touching `[start, end)` (Dhaka days).
pub async fn list_events(
    pool: &SqlitePool,
    start: &str,
    end: &str,
) -> Result<Vec<EventRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.calendar_id, c.name AS calendar_name, c.color AS calendar_color,
                e.title, e.description, e.location, e.html_link, e.meet_link, e.all_day,
                e.start_at, e.end_at, e.start_day, e.end_day, e.attendee_count
         FROM google_events e JOIN google_calendars c ON c.id = e.calendar_id
         WHERE c.selected = 1 AND e.start_day < ?2 AND e.end_day >= ?1
         ORDER BY e.start_day, e.all_day DESC, e.start_at, e.title",
    )
    .bind(start)
    .bind(end)
    .fetch_all(pool)
    .await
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
            html_link: None,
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
        assert!(list_calendars(&pool).await.unwrap().is_empty());
        assert!(list_events(&pool, "2026-01-01", "2027-01-01")
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn the_primary_starts_selected_and_a_choice_survives_a_refresh() {
        let (_d, pool) = pool().await;
        upsert_calendars(&pool, &[cal("me", true), cal("team", false)])
            .await
            .unwrap();
        let rows = list_calendars(&pool).await.unwrap();
        assert_eq!(rows.iter().filter(|r| r.selected).count(), 1);
        assert!(rows[0].is_primary && rows[0].selected);

        set_selected(&pool, &["team".to_string()]).await.unwrap();
        upsert_calendars(&pool, &[cal("me", true), cal("team", false)])
            .await
            .unwrap();
        let rows = list_calendars(&pool).await.unwrap();
        assert!(!rows[0].selected && rows[1].selected);
    }

    #[tokio::test]
    async fn events_are_listed_by_day_range_for_shown_calendars_only() {
        let (_d, pool) = pool().await;
        upsert_calendars(&pool, &[cal("me", true), cal("team", false)])
            .await
            .unwrap();
        replace_events(
            &pool,
            "me",
            &[
                ev("a", "2026-12-07", "2026-12-07"),
                ev("far", "2027-02-01", "2027-02-01"),
            ],
            Some("t1"),
            "n",
        )
        .await
        .unwrap();
        // "team" is not shown, so its event never appears.
        sqlx::query("UPDATE google_calendars SET selected = 0 WHERE id = 'team'")
            .execute(&pool)
            .await
            .unwrap();
        replace_events(
            &pool,
            "team",
            &[ev("b", "2026-12-07", "2026-12-07")],
            None,
            "n",
        )
        .await
        .unwrap();
        let rows = list_events(&pool, "2026-12-01", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
        assert_eq!(rows[0].calendar_color.as_deref(), Some("#112233"));
        // A multi-day event shows on every day it touches.
        replace_events(
            &pool,
            "me",
            &[ev("trip", "2026-12-05", "2026-12-09")],
            None,
            "n",
        )
        .await
        .unwrap();
        assert_eq!(
            list_events(&pool, "2026-12-08", "2026-12-09")
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(list_events(&pool, "2026-12-10", "2026-12-11")
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn incremental_changes_upsert_delete_prune_and_store_the_token() {
        let (_d, pool) = pool().await;
        upsert_calendars(&pool, &[cal("me", true)]).await.unwrap();
        replace_events(
            &pool,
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
        let st = selected_sync_states(&pool).await.unwrap();
        assert_eq!(st[0].sync_token.as_deref(), Some("t2"));
    }

    #[tokio::test]
    async fn deselecting_a_calendar_clears_its_events_and_token() {
        let (_d, pool) = pool().await;
        upsert_calendars(&pool, &[cal("me", true)]).await.unwrap();
        replace_events(
            &pool,
            "me",
            &[ev("a", "2026-12-07", "2026-12-07")],
            Some("t"),
            "n",
        )
        .await
        .unwrap();
        set_selected(&pool, &[]).await.unwrap();
        set_selected(&pool, &["me".to_string()]).await.unwrap();
        assert!(list_events(&pool, "2026-01-01", "2027-01-01")
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            selected_sync_states(&pool).await.unwrap()[0].sync_token,
            None
        );
    }

    #[tokio::test]
    async fn wipe_clears_the_cache_but_account_wipe_keeps_the_client_id() {
        let (_d, pool) = pool().await;
        crate::db::save_setting(&pool, CLIENT_ID_KEY, "id.apps.googleusercontent.com")
            .await
            .unwrap();
        save_signed_in(&pool, Some("me@corp.example"), &["openid".to_string()])
            .await
            .unwrap();
        upsert_calendars(&pool, &[cal("me", true)]).await.unwrap();
        wipe_calendar_cache(&pool).await.unwrap();
        assert!(list_calendars(&pool).await.unwrap().is_empty());
        clear_signed_in(&pool).await.unwrap();
        let a = load_account(&pool).await.unwrap();
        assert_eq!(
            a.client_id.as_deref(),
            Some("id.apps.googleusercontent.com")
        );
        assert_eq!((a.email, a.scopes.len()), (None, 0));
    }
}
