//! Gmail unread-inbox cache: message metadata plus the incremental-sync
//! history id. Only messages that are unread and in the inbox are kept.

use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::google::gmail::ParsedMail;

pub const HISTORY_ID_KEY: &str = "gmail_history_id";
pub const SYNCED_AT_KEY: &str = "gmail_synced_at";

async fn upsert_setting(
    tx: &mut Transaction<'_, Sqlite>,
    key: &str,
    value: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn upsert_mail(tx: &mut Transaction<'_, Sqlite>, m: &ParsedMail) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO gmail_messages
           (id, thread_id, from_name, from_addr, subject, snippet, date_ms, category,
            important, starred)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
         ON CONFLICT(id) DO UPDATE SET
           thread_id = excluded.thread_id, from_name = excluded.from_name,
           from_addr = excluded.from_addr, subject = excluded.subject,
           snippet = excluded.snippet, date_ms = excluded.date_ms,
           category = excluded.category, important = excluded.important,
           starred = excluded.starred",
    )
    .bind(&m.id)
    .bind(&m.thread_id)
    .bind(&m.from_name)
    .bind(&m.from_addr)
    .bind(&m.subject)
    .bind(&m.snippet)
    .bind(m.date_ms)
    .bind(&m.category)
    .bind(m.important)
    .bind(m.starred)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// After a full read: the cache becomes exactly `mails`.
pub async fn replace_all(
    pool: &SqlitePool,
    mails: &[ParsedMail],
    history_id: Option<&str>,
    synced_at: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gmail_messages")
        .execute(&mut *tx)
        .await?;
    for m in mails {
        upsert_mail(&mut tx, m).await?;
    }
    match history_id {
        Some(h) => upsert_setting(&mut tx, HISTORY_ID_KEY, h).await?,
        None => {
            sqlx::query("DELETE FROM settings WHERE key = ?1")
                .bind(HISTORY_ID_KEY)
                .execute(&mut *tx)
                .await?;
        }
    }
    upsert_setting(&mut tx, SYNCED_AT_KEY, synced_at).await?;
    tx.commit().await
}

/// After an incremental read: apply the changes and advance the history id.
pub async fn apply_changes(
    pool: &SqlitePool,
    upserts: &[ParsedMail],
    deletes: &[String],
    history_id: &str,
    synced_at: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for id in deletes {
        sqlx::query("DELETE FROM gmail_messages WHERE id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    for m in upserts {
        upsert_mail(&mut tx, m).await?;
    }
    upsert_setting(&mut tx, HISTORY_ID_KEY, history_id).await?;
    upsert_setting(&mut tx, SYNCED_AT_KEY, synced_at).await?;
    tx.commit().await
}

/// Drop every cached message, the history id and the sync time.
pub async fn wipe_gmail_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gmail_messages")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2)")
        .bind(HISTORY_ID_KEY)
        .bind(SYNCED_AT_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[derive(sqlx::FromRow)]
struct MailRow {
    id: String,
    thread_id: String,
    from_name: Option<String>,
    from_addr: Option<String>,
    subject: String,
    snippet: String,
    date_ms: i64,
    category: String,
    important: bool,
    starred: bool,
}

pub async fn list_mails(pool: &SqlitePool) -> Result<Vec<ParsedMail>, sqlx::Error> {
    let rows: Vec<MailRow> = sqlx::query_as(
        "SELECT id, thread_id, from_name, from_addr, subject, snippet, date_ms, category,
                important, starred
         FROM gmail_messages ORDER BY date_ms DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| ParsedMail {
            id: r.id,
            thread_id: r.thread_id,
            from_name: r.from_name,
            from_addr: r.from_addr,
            subject: r.subject,
            snippet: r.snippet,
            date_ms: r.date_ms,
            category: r.category,
            important: r.important,
            starred: r.starred,
            unread_inbox: true,
        })
        .collect())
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

    pub(crate) fn mail(id: &str, thread: &str, date: i64) -> ParsedMail {
        ParsedMail {
            id: id.into(),
            thread_id: thread.into(),
            from_name: Some("Ada".into()),
            from_addr: Some("ada@x.example".into()),
            subject: "Hi".into(),
            snippet: "there".into(),
            date_ms: date,
            category: "updates".into(),
            important: true,
            starred: false,
            unread_inbox: true,
        }
    }

    #[tokio::test]
    async fn migration_replace_apply_and_wipe_on_a_temp_db() {
        let (_d, pool) = pool().await;
        assert!(list_mails(&pool).await.unwrap().is_empty());
        replace_all(
            &pool,
            &[mail("a", "t1", 1), mail("b", "t2", 2)],
            Some("100"),
            "n1",
        )
        .await
        .unwrap();
        let rows = list_mails(&pool).await.unwrap();
        assert_eq!(
            rows.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert!(rows[0].important && !rows[0].starred);
        assert_eq!(
            crate::db::load_setting(&pool, HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("100")
        );

        let mut renamed = mail("a", "t1", 5);
        renamed.subject = "New".into();
        apply_changes(&pool, &[renamed], &["b".to_string()], "120", "n2")
            .await
            .unwrap();
        let rows = list_mails(&pool).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].subject.as_str(), rows[0].date_ms), ("New", 5));
        assert_eq!(
            crate::db::load_setting(&pool, HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("120")
        );

        wipe_gmail_cache(&pool).await.unwrap();
        assert!(list_mails(&pool).await.unwrap().is_empty());
        assert_eq!(
            crate::db::load_setting(&pool, HISTORY_ID_KEY)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            crate::db::load_setting(&pool, SYNCED_AT_KEY).await.unwrap(),
            None
        );
    }
}
