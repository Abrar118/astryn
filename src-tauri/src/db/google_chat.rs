//! Google Chat catch-up cache. Read queries return the provider-neutral chat
//! board rows (the same JSON keys as Slack and Teams) so one board renders all.

use sqlx::SqlitePool;

use crate::db::google::save_sync_value_tx;

use super::slack::ThreadRow;
use super::teams::{ChatConversationRow, ChatMessageRow};

pub const USER_ID_KEY: &str = "google_chat_user_id";
pub const SYNCED_AT_KEY: &str = "google_chat_synced_at";

const TABLES: [&str; 3] = [
    "google_chat_spaces",
    "google_chat_messages",
    "google_chat_threads",
];

#[derive(Debug, Clone)]
pub struct SpaceInsert {
    pub id: String,
    pub kind: String,
    pub name: Option<String>,
    pub unread_count: i64,
    pub has_mention: bool,
    pub latest_at: Option<String>,
    pub latest_message_id: Option<String>,
    pub latest_snippet: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MessageInsert {
    pub space_id: String,
    pub id: String,
    pub thread_id: Option<String>,
    pub user_id: Option<String>,
    pub user_name: Option<String>,
    pub text: String,
    pub is_mention: bool,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct ThreadInsert {
    pub space_id: String,
    pub thread_id: String,
    pub unread_replies: i64,
    pub has_mention: bool,
    pub latest_at: String,
    pub latest_message_id: String,
}

/// Whole-cache replace in one transaction (all-or-nothing, like Teams). The
/// viewer's Chat id and sync time are stored under `account_id`.
pub async fn replace_catchup(
    pool: &SqlitePool,
    account_id: &str,
    spaces: &[SpaceInsert],
    threads: &[ThreadInsert],
    messages: &[MessageInsert],
    user_id: Option<&str>,
    synced_at: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for t in TABLES {
        sqlx::query(&format!("DELETE FROM {t}"))
            .execute(&mut *tx)
            .await?;
    }
    for s in spaces {
        sqlx::query(
            "INSERT INTO google_chat_spaces
               (id, kind, name, unread_count, has_mention, latest_at, latest_message_id,
                latest_snippet, synced_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )
        .bind(&s.id)
        .bind(&s.kind)
        .bind(&s.name)
        .bind(s.unread_count)
        .bind(s.has_mention)
        .bind(&s.latest_at)
        .bind(&s.latest_message_id)
        .bind(&s.latest_snippet)
        .bind(synced_at)
        .execute(&mut *tx)
        .await?;
    }
    for t in threads {
        sqlx::query(
            "INSERT INTO google_chat_threads
               (space_id, thread_id, unread_replies, has_mention, latest_at, latest_message_id)
             VALUES (?1,?2,?3,?4,?5,?6)",
        )
        .bind(&t.space_id)
        .bind(&t.thread_id)
        .bind(t.unread_replies)
        .bind(t.has_mention)
        .bind(&t.latest_at)
        .bind(&t.latest_message_id)
        .execute(&mut *tx)
        .await?;
    }
    for m in messages {
        sqlx::query(
            "INSERT INTO google_chat_messages
               (space_id, id, thread_id, user_id, user_name, text, is_mention, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(space_id, id) DO NOTHING",
        )
        .bind(&m.space_id)
        .bind(&m.id)
        .bind(&m.thread_id)
        .bind(&m.user_id)
        .bind(&m.user_name)
        .bind(&m.text)
        .bind(m.is_mention)
        .bind(&m.created_at)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(u) = user_id {
        save_sync_value_tx(&mut tx, account_id, USER_ID_KEY, u).await?;
    }
    save_sync_value_tx(&mut tx, account_id, SYNCED_AT_KEY, synced_at).await?;
    tx.commit().await
}

/// Drop every cached Google Chat row, the viewer's Chat id and the sync time.
pub async fn wipe_chat_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for t in TABLES {
        sqlx::query(&format!("DELETE FROM {t}"))
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("DELETE FROM google_account_sync WHERE key IN (?1, ?2)")
        .bind(USER_ID_KEY)
        .bind(SYNCED_AT_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

pub async fn list_conversations(
    pool: &SqlitePool,
) -> Result<Vec<ChatConversationRow>, sqlx::Error> {
    sqlx::query_as::<_, ChatConversationRow>(
        "SELECT id, kind, name, NULL AS partner_user_id, unread_count, has_mention,
                0 AS unread_threads, latest_message_id AS latest_ts, latest_snippet
         FROM google_chat_spaces
         ORDER BY (latest_at IS NULL), latest_at DESC",
    )
    .fetch_all(pool)
    .await
}

pub async fn list_threads(pool: &SqlitePool) -> Result<Vec<ThreadRow>, sqlx::Error> {
    sqlx::query_as::<_, ThreadRow>(
        "SELECT t.space_id AS conversation_id, s.name AS conversation_name,
                t.thread_id AS thread_ts, t.unread_replies, t.has_mention,
                t.latest_message_id AS latest_ts
         FROM google_chat_threads t LEFT JOIN google_chat_spaces s ON s.id = t.space_id
         ORDER BY t.latest_at DESC",
    )
    .fetch_all(pool)
    .await
}

const MESSAGE_COLUMNS: &str = "m.space_id AS conversation_id, m.id AS ts, m.thread_id AS thread_ts,
        m.user_id, m.user_name, NULL AS user_avatar, m.text, m.is_mention,
        NULL AS linear_identifier, NULL AS linear_issue_id, m.created_at";

pub async fn list_mentions(pool: &SqlitePool) -> Result<Vec<ChatMessageRow>, sqlx::Error> {
    sqlx::query_as::<_, ChatMessageRow>(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM google_chat_messages m
         WHERE m.is_mention = 1 ORDER BY m.created_at DESC"
    ))
    .fetch_all(pool)
    .await
}

pub async fn list_space_messages(
    pool: &SqlitePool,
    space_id: &str,
) -> Result<Vec<ChatMessageRow>, sqlx::Error> {
    sqlx::query_as::<_, ChatMessageRow>(&format!(
        "SELECT {MESSAGE_COLUMNS} FROM google_chat_messages m
         WHERE m.space_id = ?1 ORDER BY m.created_at ASC"
    ))
    .bind(space_id)
    .fetch_all(pool)
    .await
}

/// The cached kind of a space (`dm` / `group_dm` / `channel`), for its link.
pub async fn space_kind(pool: &SqlitePool, space_id: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT kind FROM google_chat_spaces WHERE id = ?1")
        .bind(space_id)
        .fetch_optional(pool)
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

    fn space(id: &str, at: &str) -> SpaceInsert {
        SpaceInsert {
            id: id.into(),
            kind: "dm".into(),
            name: Some(id.into()),
            unread_count: 1,
            has_mention: false,
            latest_at: Some(at.into()),
            latest_message_id: Some("m1".into()),
            latest_snippet: Some("hi".into()),
        }
    }

    fn msg(space: &str, id: &str, mention: bool) -> MessageInsert {
        MessageInsert {
            space_id: space.into(),
            id: id.into(),
            thread_id: None,
            user_id: Some("users/7".into()),
            user_name: Some("Ada".into()),
            text: "hello".into(),
            is_mention: mention,
            created_at: format!("2026-12-10T10:00:0{id}Z"),
        }
    }

    #[tokio::test]
    async fn migration_replace_and_reads_work_on_a_temp_db() {
        let (_d, pool) = pool().await;
        crate::db::google::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        assert!(list_conversations(&pool).await.unwrap().is_empty());
        replace_catchup(
            &pool,
            "a1",
            &[
                space("A", "2026-12-10T10:00:01Z"),
                space("B", "2026-12-10T10:00:05Z"),
            ],
            &[ThreadInsert {
                space_id: "A".into(),
                thread_id: "T".into(),
                unread_replies: 2,
                has_mention: false,
                latest_at: "2026-12-10T10:00:01Z".into(),
                latest_message_id: "m2".into(),
            }],
            &[
                msg("A", "1", false),
                msg("A", "2", true),
                msg("A", "2", true),
            ],
            Some("users/1"),
            "2026-12-10T10:01:00Z",
        )
        .await
        .unwrap();
        let convs = list_conversations(&pool).await.unwrap();
        assert_eq!(
            convs.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ["B", "A"]
        );
        assert_eq!(list_mentions(&pool).await.unwrap().len(), 1);
        assert_eq!(list_space_messages(&pool, "A").await.unwrap().len(), 2);
        let threads = list_threads(&pool).await.unwrap();
        assert_eq!(
            (
                threads[0].thread_ts.as_str(),
                threads[0].unread_replies,
                threads[0].conversation_name.as_deref()
            ),
            ("T", 2, Some("A"))
        );
        assert_eq!(space_kind(&pool, "A").await.unwrap().as_deref(), Some("dm"));
        assert_eq!(
            crate::db::google::load_sync_value(&pool, "a1", USER_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("users/1")
        );
        // A second sync replaces the first and keeps the identity when none is given.
        replace_catchup(&pool, "a1", &[], &[], &[], None, "2026-12-10T10:06:00Z")
            .await
            .unwrap();
        assert!(list_conversations(&pool).await.unwrap().is_empty());
        assert!(list_threads(&pool).await.unwrap().is_empty());
        assert!(crate::db::google::load_sync_value(&pool, "a1", USER_ID_KEY)
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn wipe_clears_rows_identity_and_sync_time() {
        let (_d, pool) = pool().await;
        crate::db::google::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        replace_catchup(
            &pool,
            "a1",
            &[space("A", "t")],
            &[],
            &[msg("A", "1", false)],
            Some("users/1"),
            "n",
        )
        .await
        .unwrap();
        wipe_chat_cache(&pool).await.unwrap();
        assert!(list_conversations(&pool).await.unwrap().is_empty());
        assert!(list_space_messages(&pool, "A").await.unwrap().is_empty());
        assert_eq!(
            crate::db::google::load_sync_value(&pool, "a1", USER_ID_KEY)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            crate::db::google::load_sync_value(&pool, "a1", SYNCED_AT_KEY)
                .await
                .unwrap(),
            None
        );
    }
}
