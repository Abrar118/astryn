//! Storage for paired phone sessions and push endpoints.

// Used by the phone server added in the next step.
#![allow(dead_code)]

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, SqlitePool, Transaction};
use time::{Duration, OffsetDateTime};

use crate::google::calendar::{format_instant, parse_instant};

const MAX_SESSIONS: i64 = 10;
const MAX_NAME_CHARS: usize = 40;
const IDLE_EXPIRY: Duration = Duration::days(30);
const MAX_AGE: Duration = Duration::days(90);
const TOUCH_INTERVAL: Duration = Duration::minutes(10);

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PhoneRow {
    pub id: i64,
    pub name: String,
    pub created_at: String,
    pub last_used_at: String,
    pub notifications: bool,
}

/// Generates 32 random bytes encoded as unpadded URL-safe base64.
pub fn new_token() -> Option<String> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).ok()?;
    Some(URL_SAFE_NO_PAD.encode(buf))
}

/// Lowercase hex SHA-256 hash of a session token.
pub fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn clean_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter_map(|c| {
            if c == '\r' || c == '\n' || c == '\t' || c == '\u{2028}' || c == '\u{2029}' {
                Some(' ')
            } else if c.is_control() {
                None
            } else {
                Some(c)
            }
        })
        .collect();
    let one_line = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let bounded: String = one_line.chars().take(MAX_NAME_CHARS).collect();
    let trimmed = bounded.trim();
    if trimmed.is_empty() {
        "Phone".to_string()
    } else {
        trimmed.to_string()
    }
}

async fn delete_session_tx(tx: &mut Transaction<'_, Sqlite>, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query("DELETE FROM phone_push WHERE session_id = ?1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    let res = sqlx::query("DELETE FROM phone_sessions WHERE id = ?1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(res.rows_affected() == 1)
}

/// Inserts a paired phone session, keeping at most 10 by dropping the least recently used.
pub async fn create(
    pool: &SqlitePool,
    token_hash: &str,
    name: &str,
    now: &str,
) -> Result<i64, sqlx::Error> {
    let name = clean_name(name);
    let mut tx = pool.begin().await?;
    let res = sqlx::query(
        "INSERT INTO phone_sessions (token_hash, name, created_at, last_used_at)
         VALUES (?1, ?2, ?3, ?3)",
    )
    .bind(token_hash)
    .bind(&name)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let id = res.last_insert_rowid();

    let mut others: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, last_used_at FROM phone_sessions WHERE id != ?1")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    if others.len() as i64 >= MAX_SESSIONS {
        others.sort_by(|(id_a, ts_a), (id_b, ts_b)| {
            match (parse_instant(ts_a), parse_instant(ts_b)) {
                (Some(a), Some(b)) => a.cmp(&b),
                _ => ts_a.cmp(ts_b),
            }
            .then_with(|| id_a.cmp(id_b))
        });
        let excess = others.len() + 1 - MAX_SESSIONS as usize;
        for (old_id, _) in others.into_iter().take(excess) {
            delete_session_tx(&mut tx, old_id).await?;
        }
    }

    tx.commit().await?;
    Ok(id)
}

/// Verifies a raw token, drops expired sessions, and refreshes `last_used_at` after 10 minutes.
pub async fn authenticate(
    pool: &SqlitePool,
    token: &str,
    now: OffsetDateTime,
) -> Result<Option<i64>, sqlx::Error> {
    let token_hash = hash(token);
    let row: Option<(i64, String, String)> = sqlx::query_as(
        "SELECT id, created_at, last_used_at FROM phone_sessions WHERE token_hash = ?1",
    )
    .bind(&token_hash)
    .fetch_optional(pool)
    .await?;

    let Some((id, created_at, last_used_at)) = row else {
        return Ok(None);
    };

    let expired = match (parse_instant(&created_at), parse_instant(&last_used_at)) {
        (Some(created), Some(last_used)) => {
            now - last_used > IDLE_EXPIRY || now - created > MAX_AGE
        }
        _ => true,
    };

    if expired {
        let mut tx = pool.begin().await?;
        delete_session_tx(&mut tx, id).await?;
        tx.commit().await?;
        super::events::notify_session_removed(pool, id);
        return Ok(None);
    }

    if let Some(last_used) = parse_instant(&last_used_at) {
        if now - last_used > TOUCH_INTERVAL {
            sqlx::query("UPDATE phone_sessions SET last_used_at = ?1 WHERE id = ?2")
                .bind(format_instant(now))
                .bind(id)
                .execute(pool)
                .await?;
        }
    }

    Ok(Some(id))
}

/// Lists paired phone sessions without their token hashes, newest used first.
pub async fn list(pool: &SqlitePool) -> Result<Vec<PhoneRow>, sqlx::Error> {
    let mut rows = sqlx::query_as::<_, PhoneRow>(
        "SELECT
           s.id,
           s.name,
           s.created_at,
           s.last_used_at,
           EXISTS(SELECT 1 FROM phone_push p WHERE p.session_id = s.id) AS notifications
         FROM phone_sessions s",
    )
    .fetch_all(pool)
    .await?;
    rows.sort_by(|a, b| {
        match (
            parse_instant(&b.last_used_at),
            parse_instant(&a.last_used_at),
        ) {
            (Some(bt), Some(at)) => bt.cmp(&at),
            _ => b.last_used_at.cmp(&a.last_used_at),
        }
        .then_with(|| b.id.cmp(&a.id))
    });
    Ok(rows)
}

/// Checks whether a session still exists and has not expired without refreshing `last_used_at`.
pub async fn session_active(pool: &SqlitePool, id: i64, now: OffsetDateTime) -> bool {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT created_at, last_used_at FROM phone_sessions WHERE id = ?1")
            .bind(id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
    let Some((created_at, last_used_at)) = row else {
        return false;
    };
    match (parse_instant(&created_at), parse_instant(&last_used_at)) {
        (Some(created), Some(last_used)) => {
            now - last_used <= IDLE_EXPIRY && now - created <= MAX_AGE
        }
        _ => false,
    }
}

pub async fn remove(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let removed = delete_session_tx(&mut tx, id).await?;
    tx.commit().await?;
    if removed {
        super::events::notify_session_removed(pool, id);
    }
    Ok(removed)
}

pub async fn remove_all(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM phone_push")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM phone_sessions")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    super::events::notify_all_sessions_removed(pool);
    Ok(())
}

pub async fn wipe(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    remove_all(pool).await
}

pub async fn set_push(
    pool: &SqlitePool,
    session_id: i64,
    endpoint: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO phone_push (session_id, endpoint)
         VALUES (?1, ?2)
         ON CONFLICT(session_id) DO UPDATE SET endpoint = excluded.endpoint",
    )
    .bind(session_id)
    .bind(endpoint)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn clear_push(pool: &SqlitePool, session_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM phone_push WHERE session_id = ?1")
        .bind(session_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_push(pool: &SqlitePool) -> Result<Vec<(i64, String)>, sqlx::Error> {
    sqlx::query_as("SELECT session_id, endpoint FROM phone_push ORDER BY session_id ASC")
        .fetch_all(pool)
        .await
}

pub async fn clear_push_endpoint(pool: &SqlitePool, endpoint: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM phone_push WHERE endpoint = ?1")
        .bind(endpoint)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    #[tokio::test]
    async fn stores_only_token_hash_and_not_the_token() {
        let (_d, pool) = pool().await;
        let token = new_token().unwrap();
        assert_eq!(token.len(), 43);
        assert!(token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));

        let digest = hash(&token);
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(digest, token);

        let now = datetime!(2026-12-30 09:00:00 UTC);
        let id = create(&pool, &digest, "Pixel", &format_instant(now))
            .await
            .unwrap();

        let stored: String =
            sqlx::query_scalar("SELECT token_hash FROM phone_sessions WHERE id = ?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored, digest);
        assert_ne!(stored, token);

        assert_eq!(authenticate(&pool, &token, now).await.unwrap(), Some(id));
        assert_eq!(authenticate(&pool, "wrong", now).await.unwrap(), None);

        let rows = list(&pool).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Pixel");
        assert!(!rows[0].notifications);
        let json = serde_json::to_string(&rows).unwrap();
        assert!(!json.contains(&digest));
        assert!(!json.contains(&token));
    }

    #[tokio::test]
    async fn cleans_session_name_to_one_line_and_falls_back_to_phone() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        create(&pool, &hash("t1"), "My\nPhone\u{0000}\tPro", now)
            .await
            .unwrap();
        create(&pool, &hash("t2"), " \r\n\u{0007} ", now)
            .await
            .unwrap();
        create(&pool, &hash("t3"), &"a".repeat(60), now)
            .await
            .unwrap();

        let names: Vec<String> = list(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert!(names.contains(&"My Phone Pro".to_string()));
        assert!(names.contains(&"Phone".to_string()));
        assert!(names.contains(&"a".repeat(40)));
    }

    #[tokio::test]
    async fn authenticate_enforces_idle_expiry_with_exact_limit() {
        let (_d, pool) = pool().await;
        let token = new_token().unwrap();
        let created = datetime!(2026-11-01 12:00:00 UTC);
        let id = create(&pool, &hash(&token), "Phone A", &format_instant(created))
            .await
            .unwrap();

        let exact_limit = created + Duration::days(30);
        assert_eq!(
            authenticate(&pool, &token, exact_limit).await.unwrap(),
            Some(id)
        );
        // That check refreshed last_used_at to exact_limit.
        let past_limit = exact_limit + Duration::days(30) + Duration::seconds(1);
        set_push(&pool, id, "https://push.example/1").await.unwrap();
        assert_eq!(authenticate(&pool, &token, past_limit).await.unwrap(), None);
        assert!(list(&pool).await.unwrap().is_empty());
        assert!(list_push(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn authenticate_enforces_max_age_with_exact_limit() {
        let (_d, pool) = pool().await;
        let token = new_token().unwrap();
        let created = datetime!(2026-09-01 12:00:00 UTC);
        let id = create(&pool, &hash(&token), "Phone B", &format_instant(created))
            .await
            .unwrap();

        let recent = created + Duration::days(89);
        sqlx::query("UPDATE phone_sessions SET last_used_at = ?1 WHERE id = ?2")
            .bind(format_instant(recent))
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        set_push(&pool, id, "https://push.example/2").await.unwrap();

        let exact_limit = created + Duration::days(90);
        assert_eq!(
            authenticate(&pool, &token, exact_limit).await.unwrap(),
            Some(id)
        );

        let past_limit = exact_limit + Duration::seconds(1);
        assert_eq!(authenticate(&pool, &token, past_limit).await.unwrap(), None);
        assert!(list(&pool).await.unwrap().is_empty());
        assert!(list_push(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn authenticate_refreshes_last_used_only_after_ten_minutes() {
        let (_d, pool) = pool().await;
        let token = new_token().unwrap();
        let created = datetime!(2026-12-30 09:00:00 UTC);
        let id = create(&pool, &hash(&token), "Phone C", &format_instant(created))
            .await
            .unwrap();

        let at_ten = created + Duration::minutes(10);
        assert_eq!(authenticate(&pool, &token, at_ten).await.unwrap(), Some(id));
        let last_used: String =
            sqlx::query_scalar("SELECT last_used_at FROM phone_sessions WHERE id = ?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(last_used, format_instant(created));

        let after_ten = at_ten + Duration::seconds(1);
        assert_eq!(
            authenticate(&pool, &token, after_ten).await.unwrap(),
            Some(id)
        );
        let refreshed: String =
            sqlx::query_scalar("SELECT last_used_at FROM phone_sessions WHERE id = ?1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(refreshed, format_instant(after_ten));
    }

    #[tokio::test]
    async fn eleventh_session_drops_the_least_recently_used() {
        let (_d, pool) = pool().await;
        let start = datetime!(2026-12-01 00:00:00 UTC);
        let mut ids = Vec::new();
        for i in 0..10 {
            let ts = format_instant(start + Duration::hours(i));
            let id = create(&pool, &hash(&format!("tok-{i}")), &format!("P{i}"), &ts)
                .await
                .unwrap();
            ids.push(id);
        }

        // Touch the first session so session index 1 becomes the least recently used.
        let touched = format_instant(start + Duration::hours(20));
        sqlx::query("UPDATE phone_sessions SET last_used_at = ?1 WHERE id = ?2")
            .bind(&touched)
            .bind(ids[0])
            .execute(&pool)
            .await
            .unwrap();
        set_push(&pool, ids[1], "https://push.example/lru")
            .await
            .unwrap();

        let eleventh = create(
            &pool,
            &hash("tok-10"),
            "P10",
            &format_instant(start + Duration::hours(21)),
        )
        .await
        .unwrap();

        let remaining: Vec<i64> = list(&pool)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(remaining.len(), 10);
        assert!(remaining.contains(&ids[0]));
        assert!(remaining.contains(&eleventh));
        assert!(!remaining.contains(&ids[1]));
        assert!(list_push(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn removing_a_session_removes_its_push_row() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        let a = create(&pool, &hash("a"), "A", now).await.unwrap();
        let b = create(&pool, &hash("b"), "B", now).await.unwrap();

        set_push(&pool, a, "https://push.example/a").await.unwrap();
        set_push(&pool, a, "https://push.example/a2").await.unwrap();
        set_push(&pool, b, "https://push.example/b").await.unwrap();

        assert_eq!(
            list_push(&pool).await.unwrap(),
            vec![
                (a, "https://push.example/a2".to_string()),
                (b, "https://push.example/b".to_string()),
            ]
        );
        assert!(list(&pool).await.unwrap().iter().all(|r| r.notifications));

        assert!(remove(&pool, a).await.unwrap());
        assert!(!remove(&pool, a).await.unwrap());
        assert_eq!(
            list_push(&pool).await.unwrap(),
            vec![(b, "https://push.example/b".to_string())]
        );

        clear_push_endpoint(&pool, "https://push.example/b")
            .await
            .unwrap();
        assert!(list_push(&pool).await.unwrap().is_empty());

        set_push(&pool, b, "https://push.example/b2").await.unwrap();
        clear_push(&pool, b).await.unwrap();
        assert!(list_push(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn wipe_clears_sessions_and_push_rows() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        let id = create(&pool, &hash("a"), "A", now).await.unwrap();
        set_push(&pool, id, "https://push.example/a").await.unwrap();

        wipe(&pool).await.unwrap();

        assert!(list(&pool).await.unwrap().is_empty());
        assert!(list_push(&pool).await.unwrap().is_empty());
    }
}
