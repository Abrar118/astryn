//! Named chat channels for the local assistant.
//! `Main` (id 1) always exists; other channels hold their own history and an
//! optional purpose that steers the assistant there.

use serde::Serialize;
use sqlx::{Executor, Sqlite, SqliteConnection, SqlitePool};

pub const MAIN_ID: i64 = 1;
pub const MAX_CHANNELS: i64 = 20;

const MAIN_NAME: &str = "Main";
const MAIN_CREATED_AT: &str = "1970-01-01T00:00:00Z";
const MAX_NAME_CHARS: usize = 40;
const MAX_PURPOSE_CHARS: usize = 1_000;
const MAX_PREVIEW_CHARS: usize = 120;

pub(crate) const BAD_NAME_MSG: &str = "Name must be 1 to 40 characters on one line.";
pub(crate) const BAD_PURPOSE_MSG: &str = "Purpose must be at most 1,000 characters.";
pub(crate) const LIMIT_MSG: &str = "You can have up to 20 channels.";
pub(crate) const DUPLICATE_MSG: &str = "A channel with this name already exists.";
pub(crate) const MAIN_PROTECTED_MSG: &str = "Main can't be renamed or deleted.";
pub(crate) const NOT_FOUND_MSG: &str = "This channel no longer exists.";
const INTERNAL_ERR_MSG: &str = "Internal error.";

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelRow {
    pub id: i64,
    pub name: String,
    pub purpose: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelView {
    pub id: i64,
    pub name: String,
    pub purpose: String,
    pub last_message: Option<String>,
    pub last_role: Option<String>,
    pub last_at: Option<String>,
    pub unread: bool,
}

#[derive(sqlx::FromRow)]
struct ChannelListRow {
    id: i64,
    name: String,
    purpose: String,
    last_message: Option<String>,
    last_role: Option<String>,
    last_at: Option<String>,
    unread: bool,
}

impl ChannelListRow {
    fn into_view(self) -> ChannelView {
        ChannelView {
            id: self.id,
            name: self.name,
            purpose: self.purpose,
            last_message: self.last_message.map(|m| format_preview(&m)),
            last_role: self.last_role,
            last_at: self.last_at,
            unread: self.unread,
        }
    }
}

fn validate_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > MAX_NAME_CHARS {
        return Err(BAD_NAME_MSG.to_string());
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(BAD_NAME_MSG.to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_purpose(raw: &str) -> Result<String, String> {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed = normalized.trim();
    if trimmed.chars().count() > MAX_PURPOSE_CHARS {
        return Err(BAD_PURPOSE_MSG.to_string());
    }
    if trimmed.chars().any(|c| c.is_control() && c != '\n') {
        return Err(BAD_PURPOSE_MSG.to_string());
    }
    Ok(trimmed.to_string())
}

fn names_match(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn format_preview(raw: &str) -> String {
    let mut out = String::new();
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.chars().count() > MAX_PREVIEW_CHARS {
        let cut = out
            .char_indices()
            .nth(MAX_PREVIEW_CHARS)
            .map(|(i, _)| i)
            .unwrap_or(out.len());
        out.truncate(cut);
        out.push('…');
    }
    out
}

async fn ensure_main_in<'e, E>(exec: E) -> Result<(), sqlx::Error>
where
    E: Executor<'e, Database = Sqlite>,
{
    sqlx::query(
        "INSERT OR IGNORE INTO assistant_channels (id, name, purpose, read_message_id, created_at)
         VALUES (?1, ?2, '', 0, ?3)",
    )
    .bind(MAIN_ID)
    .bind(MAIN_NAME)
    .bind(MAIN_CREATED_AT)
    .execute(exec)
    .await?;
    Ok(())
}

/// Ensures the default `Main` channel (id 1) exists after a module-data wipe.
pub async fn ensure_main(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    ensure_main_in(pool).await
}

async fn fetch_view(
    conn: &mut SqliteConnection,
    id: i64,
) -> Result<Option<ChannelView>, sqlx::Error> {
    let row = sqlx::query_as::<_, ChannelListRow>(
        "SELECT
           c.id,
           c.name,
           c.purpose,
           lm.content AS last_message,
           lm.role AS last_role,
           lm.created_at AS last_at,
           EXISTS (
             SELECT 1
             FROM assistant_messages m
             WHERE m.channel_id = c.id
               AND m.role = 'assistant'
               AND m.id > c.read_message_id
           ) AS unread
         FROM assistant_channels c
         LEFT JOIN assistant_messages lm
           ON lm.id = (
             SELECT MAX(m2.id)
             FROM assistant_messages m2
             WHERE m2.channel_id = c.id
           )
         WHERE c.id = ?1",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(ChannelListRow::into_view))
}

/// Lists all channels with `Main` first, then the others by newest message (or
/// `created_at` when empty), newest first. Runs as a single SQL query.
pub async fn list(pool: &SqlitePool) -> Result<Vec<ChannelView>, sqlx::Error> {
    ensure_main(pool).await?;
    let rows = sqlx::query_as::<_, ChannelListRow>(
        "SELECT
           c.id,
           c.name,
           c.purpose,
           lm.content AS last_message,
           lm.role AS last_role,
           lm.created_at AS last_at,
           EXISTS (
             SELECT 1
             FROM assistant_messages m
             WHERE m.channel_id = c.id
               AND m.role = 'assistant'
               AND m.id > c.read_message_id
           ) AS unread
         FROM assistant_channels c
         LEFT JOIN assistant_messages lm
           ON lm.id = (
             SELECT MAX(m2.id)
             FROM assistant_messages m2
             WHERE m2.channel_id = c.id
           )
         ORDER BY
           (c.id = ?1) DESC,
           COALESCE(lm.created_at, c.created_at) DESC,
           c.id DESC",
    )
    .bind(MAIN_ID)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(ChannelListRow::into_view).collect())
}

pub async fn get(pool: &SqlitePool, id: i64) -> Result<Option<ChannelRow>, sqlx::Error> {
    ensure_main(pool).await?;
    sqlx::query_as::<_, ChannelRow>(
        "SELECT id, name, purpose
         FROM assistant_channels
         WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn create(
    pool: &SqlitePool,
    name: &str,
    purpose: &str,
    now: &str,
) -> Result<ChannelView, String> {
    let clean_name = validate_name(name)?;
    let clean_purpose = validate_purpose(purpose)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    ensure_main_in(&mut *tx)
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    let existing: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM assistant_channels")
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    if existing.iter().any(|(_, n)| names_match(n, &clean_name)) {
        return Err(DUPLICATE_MSG.to_string());
    }
    if existing.len() as i64 >= MAX_CHANNELS {
        return Err(LIMIT_MSG.to_string());
    }
    let res = sqlx::query(
        "INSERT INTO assistant_channels (name, purpose, read_message_id, created_at)
         VALUES (?1, ?2, 0, ?3)",
    )
    .bind(&clean_name)
    .bind(&clean_purpose)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    let id = res.last_insert_rowid();
    tx.commit()
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    Ok(ChannelView {
        id,
        name: clean_name,
        purpose: clean_purpose,
        last_message: None,
        last_role: None,
        last_at: None,
        unread: false,
    })
}

pub async fn update(
    pool: &SqlitePool,
    id: i64,
    name: &str,
    purpose: &str,
) -> Result<ChannelView, String> {
    let clean_name = validate_name(name)?;
    let clean_purpose = validate_purpose(purpose)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    ensure_main_in(&mut *tx)
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    let existing: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM assistant_channels")
        .fetch_all(&mut *tx)
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    let Some((_, current_name)) = existing.iter().find(|(row_id, _)| *row_id == id) else {
        return Err(NOT_FOUND_MSG.to_string());
    };
    if id == MAIN_ID && clean_name != *current_name {
        return Err(MAIN_PROTECTED_MSG.to_string());
    }
    if existing
        .iter()
        .any(|(row_id, n)| *row_id != id && names_match(n, &clean_name))
    {
        return Err(DUPLICATE_MSG.to_string());
    }
    sqlx::query(
        "UPDATE assistant_channels
         SET name = ?1, purpose = ?2
         WHERE id = ?3",
    )
    .bind(&clean_name)
    .bind(&clean_purpose)
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    let view = fetch_view(&mut *tx, id)
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?
        .ok_or_else(|| NOT_FOUND_MSG.to_string())?;
    tx.commit()
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    Ok(view)
}

pub async fn delete(pool: &SqlitePool, id: i64) -> Result<(), String> {
    if id == MAIN_ID {
        return Err(MAIN_PROTECTED_MSG.to_string());
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    let res = sqlx::query("DELETE FROM assistant_channels WHERE id = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    if res.rows_affected() != 1 {
        return Err(NOT_FOUND_MSG.to_string());
    }
    sqlx::query("DELETE FROM assistant_messages WHERE channel_id = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    tx.commit()
        .await
        .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    Ok(())
}

pub async fn mark_read(pool: &SqlitePool, id: i64) -> Result<(), String> {
    let res = sqlx::query(
        "UPDATE assistant_channels
         SET read_message_id = COALESCE(
           (SELECT MAX(id) FROM assistant_messages WHERE channel_id = ?1),
           0
         )
         WHERE id = ?1",
    )
    .bind(id)
    .execute(pool)
    .await
    .map_err(|_| INTERNAL_ERR_MSG.to_string())?;
    if res.rows_affected() != 1 {
        return Err(NOT_FOUND_MSG.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::store;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    #[test]
    fn validates_name_and_purpose_limits_and_control_chars() {
        assert_eq!(validate_name("  Work  ").unwrap(), "Work");
        assert_eq!(validate_name(&"a".repeat(40)).unwrap().len(), 40);
        assert_eq!(validate_name(&"é".repeat(40)).unwrap().chars().count(), 40);
        let long_name = "a".repeat(41);
        for bad in [
            "",
            "   ",
            long_name.as_str(),
            "two\nlines",
            "two\rlines",
            "tab\there",
            "bad\x00char",
        ] {
            assert_eq!(validate_name(bad).unwrap_err(), BAD_NAME_MSG, "{bad:?}");
        }

        assert_eq!(validate_purpose("  ").unwrap(), "");
        assert_eq!(
            validate_purpose("line 1\r\nline 2").unwrap(),
            "line 1\nline 2"
        );
        assert_eq!(
            validate_purpose(&"p".repeat(1_000))
                .unwrap()
                .chars()
                .count(),
            1_000
        );
        assert_eq!(
            validate_purpose(&"p".repeat(1_001)).unwrap_err(),
            BAD_PURPOSE_MSG
        );
        assert_eq!(validate_purpose("bad\ttab").unwrap_err(), BAD_PURPOSE_MSG);
        assert_eq!(
            validate_purpose("bare\rreturn").unwrap_err(),
            BAD_PURPOSE_MSG
        );
        assert_eq!(validate_purpose("bad\x00nul").unwrap_err(), BAD_PURPOSE_MSG);
    }

    #[test]
    fn preview_collapses_whitespace_and_truncates_at_120_chars() {
        assert_eq!(format_preview("  one\n\ttwo   three  "), "one two three");
        let exact = "é".repeat(120);
        assert_eq!(format_preview(&exact), exact);
        let over = format!("{}z", "é".repeat(120));
        assert_eq!(format_preview(&over), format!("{}…", "é".repeat(120)));
    }

    #[tokio::test]
    async fn enforces_case_insensitive_names_including_non_ascii_and_20_cap() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";

        assert_eq!(
            create(&pool, "main", "", now).await.unwrap_err(),
            DUPLICATE_MSG
        );
        let cafe = create(&pool, "Café", "Coffee notes", now).await.unwrap();
        assert_eq!(
            create(&pool, "café", "", now).await.unwrap_err(),
            DUPLICATE_MSG
        );
        assert_eq!(
            create(&pool, "CAFÉ", "", now).await.unwrap_err(),
            DUPLICATE_MSG
        );

        // Main (1) + Café (2) + 18 more = 20 total.
        for i in 3..=20 {
            create(&pool, &format!("Channel {i}"), "", now)
                .await
                .unwrap();
        }
        assert_eq!(
            create(&pool, "Channel 21", "", now).await.unwrap_err(),
            LIMIT_MSG
        );
        assert_eq!(list(&pool).await.unwrap().len(), 20);

        // Updating a channel to its own name (or case variant) is allowed; clashing with another is not.
        let updated = update(&pool, cafe.id, "café", "Updated").await.unwrap();
        assert_eq!(updated.name, "café");
        assert_eq!(updated.purpose, "Updated");
        assert_eq!(
            update(&pool, cafe.id, "CHANNEL 3", "").await.unwrap_err(),
            DUPLICATE_MSG
        );
    }

    #[tokio::test]
    async fn main_refuses_rename_and_delete_but_accepts_purpose() {
        let (_d, pool) = pool().await;
        assert_eq!(
            update(&pool, MAIN_ID, "General", "").await.unwrap_err(),
            MAIN_PROTECTED_MSG
        );
        assert_eq!(
            update(&pool, MAIN_ID, "main", "").await.unwrap_err(),
            MAIN_PROTECTED_MSG
        );
        assert_eq!(
            delete(&pool, MAIN_ID).await.unwrap_err(),
            MAIN_PROTECTED_MSG
        );

        let updated = update(&pool, MAIN_ID, "  Main  ", "Keep replies short.")
            .await
            .unwrap();
        assert_eq!(updated.id, MAIN_ID);
        assert_eq!(updated.name, "Main");
        assert_eq!(updated.purpose, "Keep replies short.");
        assert_eq!(
            get(&pool, MAIN_ID).await.unwrap().unwrap().purpose,
            "Keep replies short."
        );
    }

    #[tokio::test]
    async fn delete_removes_only_its_own_messages_and_rejects_unknown_id() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        let work = create(&pool, "Work", "", now).await.unwrap();
        store::add_message(&pool, MAIN_ID, "user", "keep me", now)
            .await
            .unwrap();
        store::add_message(&pool, work.id, "user", "remove me", now)
            .await
            .unwrap();

        delete(&pool, work.id).await.unwrap();
        assert_eq!(delete(&pool, work.id).await.unwrap_err(), NOT_FOUND_MSG);
        assert_eq!(delete(&pool, 999).await.unwrap_err(), NOT_FOUND_MSG);
        assert!(store::list_messages(&pool, work.id, 10)
            .await
            .unwrap()
            .is_empty());
        let main_msgs = store::list_messages(&pool, MAIN_ID, 10).await.unwrap();
        assert_eq!(main_msgs.len(), 1);
        assert_eq!(main_msgs[0].content, "keep me");
    }

    #[tokio::test]
    async fn unread_tracks_assistant_messages_mark_read_and_clear_messages() {
        let (_d, pool) = pool().await;
        let work = create(&pool, "Work", "", "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        assert!(!work.unread);

        // User messages alone do not make a channel unread.
        store::add_message(&pool, work.id, "user", "hi", "2026-12-30T09:01:00Z")
            .await
            .unwrap();
        let rows = list(&pool).await.unwrap();
        let w = rows.iter().find(|c| c.id == work.id).unwrap();
        assert!(!w.unread);
        assert_eq!(w.last_message.as_deref(), Some("hi"));
        assert_eq!(w.last_role.as_deref(), Some("user"));

        // Assistant message flips unread on.
        store::add_message(
            &pool,
            work.id,
            "assistant",
            "hello back",
            "2026-12-30T09:02:00Z",
        )
        .await
        .unwrap();
        let rows = list(&pool).await.unwrap();
        let w = rows.iter().find(|c| c.id == work.id).unwrap();
        assert!(w.unread);
        assert_eq!(w.last_role.as_deref(), Some("assistant"));

        // mark_read clears unread.
        mark_read(&pool, work.id).await.unwrap();
        let rows = list(&pool).await.unwrap();
        assert!(!rows.iter().find(|c| c.id == work.id).unwrap().unread);
        assert_eq!(mark_read(&pool, 999).await.unwrap_err(), NOT_FOUND_MSG);

        // clear_messages resets read_message_id so a new assistant message is unread even if id repeats.
        store::clear_messages(&pool).await.unwrap();
        let rows = list(&pool).await.unwrap();
        let w = rows.iter().find(|c| c.id == work.id).unwrap();
        assert!(!w.unread);
        assert_eq!(w.last_message, None);

        store::add_message(&pool, work.id, "assistant", "fresh", "2026-12-30T09:03:00Z")
            .await
            .unwrap();
        let rows = list(&pool).await.unwrap();
        assert!(rows.iter().find(|c| c.id == work.id).unwrap().unread);
    }

    #[tokio::test]
    async fn list_orders_main_first_then_newest_activity() {
        let (_d, pool) = pool().await;
        let alpha = create(&pool, "Alpha", "", "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        let beta = create(&pool, "Beta", "", "2026-12-30T09:05:00Z")
            .await
            .unwrap();
        let gamma = create(&pool, "Gamma", "", "2026-12-30T09:02:00Z")
            .await
            .unwrap();
        store::add_message(&pool, MAIN_ID, "user", "old main", "2026-12-30T08:00:00Z")
            .await
            .unwrap();
        store::add_message(
            &pool,
            alpha.id,
            "user",
            "newest msg",
            "2026-12-30T09:10:00Z",
        )
        .await
        .unwrap();

        let ids: Vec<i64> = list(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(ids, vec![MAIN_ID, alpha.id, beta.id, gamma.id]);
    }

    #[tokio::test]
    async fn ensure_main_restores_main_after_wipe() {
        let (_d, pool) = pool().await;
        create(&pool, "Work", "", "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        store::wipe(&pool).await.unwrap();

        let rows = list(&pool).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, MAIN_ID);
        assert_eq!(rows[0].name, "Main");

        store::wipe(&pool).await.unwrap();
        let main = get(&pool, MAIN_ID).await.unwrap().unwrap();
        assert_eq!(main.id, MAIN_ID);
        assert_eq!(main.name, "Main");
    }
}
