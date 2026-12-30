//! Gmail unread-inbox cache: per-account message metadata plus each account's
//! incremental-sync history id and synced-at time in `google_account_sync`.

use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::db::google::save_sync_value_tx;
use crate::google::gmail::{AccountMail, ParsedMail};

pub const HISTORY_ID_KEY: &str = "gmail_history_id";
pub const SYNCED_AT_KEY: &str = "gmail_synced_at";

async fn upsert_mail(
    tx: &mut Transaction<'_, Sqlite>,
    account_id: &str,
    m: &ParsedMail,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO gmail_messages
           (account_id, id, thread_id, from_name, from_addr, subject, snippet, date_ms, category,
            important, starred)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
         ON CONFLICT(account_id, id) DO UPDATE SET
           thread_id = excluded.thread_id, from_name = excluded.from_name,
           from_addr = excluded.from_addr, subject = excluded.subject,
           snippet = excluded.snippet, date_ms = excluded.date_ms,
           category = excluded.category, important = excluded.important,
           starred = excluded.starred",
    )
    .bind(account_id)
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

/// After a full read for `account_id`: that account's cache becomes `mails`.
/// Other accounts' messages and history ids stay untouched.
pub async fn replace_all(
    pool: &SqlitePool,
    account_id: &str,
    mails: &[ParsedMail],
    history_id: Option<&str>,
    synced_at: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gmail_messages WHERE account_id = ?1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    for m in mails {
        upsert_mail(&mut tx, account_id, m).await?;
    }
    match history_id {
        Some(h) => save_sync_value_tx(&mut tx, account_id, HISTORY_ID_KEY, h).await?,
        None => {
            sqlx::query("DELETE FROM google_account_sync WHERE account_id = ?1 AND key = ?2")
                .bind(account_id)
                .bind(HISTORY_ID_KEY)
                .execute(&mut *tx)
                .await?;
        }
    }
    save_sync_value_tx(&mut tx, account_id, SYNCED_AT_KEY, synced_at).await?;
    tx.commit().await
}

/// After an incremental read for `account_id`: apply the changes and advance its history id.
pub async fn apply_changes(
    pool: &SqlitePool,
    account_id: &str,
    upserts: &[ParsedMail],
    deletes: &[String],
    history_id: &str,
    synced_at: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for id in deletes {
        sqlx::query("DELETE FROM gmail_messages WHERE account_id = ?1 AND id = ?2")
            .bind(account_id)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    for m in upserts {
        upsert_mail(&mut tx, account_id, m).await?;
    }
    save_sync_value_tx(&mut tx, account_id, HISTORY_ID_KEY, history_id).await?;
    save_sync_value_tx(&mut tx, account_id, SYNCED_AT_KEY, synced_at).await?;
    tx.commit().await
}

/// Drop every cached Gmail message, history id and sync time across all accounts.
pub async fn wipe_gmail_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gmail_messages")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_account_sync WHERE key IN (?1, ?2)")
        .bind(HISTORY_ID_KEY)
        .bind(SYNCED_AT_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Drop one account's cached Gmail messages, history id and sync time.
pub async fn wipe_gmail_cache_for_account(
    pool: &SqlitePool,
    account_id: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gmail_messages WHERE account_id = ?1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_account_sync WHERE account_id = ?1 AND key IN (?2, ?3)")
        .bind(account_id)
        .bind(HISTORY_ID_KEY)
        .bind(SYNCED_AT_KEY)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[derive(sqlx::FromRow)]
struct MailRow {
    account_id: String,
    account_email: Option<String>,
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

fn into_account_mail(r: MailRow) -> AccountMail {
    AccountMail {
        account_id: r.account_id,
        account_email: r.account_email.filter(|e| !e.is_empty()),
        mail: ParsedMail {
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
        },
    }
}

pub async fn list_mails(pool: &SqlitePool) -> Result<Vec<AccountMail>, sqlx::Error> {
    let rows: Vec<MailRow> = sqlx::query_as(
        "SELECT m.account_id, NULLIF(a.email, '') AS account_email,
                m.id, m.thread_id, m.from_name, m.from_addr, m.subject, m.snippet, m.date_ms,
                m.category, m.important, m.starred
         FROM gmail_messages m
         LEFT JOIN google_accounts a ON a.id = m.account_id
         ORDER BY m.date_ms DESC, m.account_id, m.id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(into_account_mail).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::google::{load_sync_value, upsert_account};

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
    async fn two_accounts_with_the_same_message_id_stay_separate() {
        let (_d, pool) = pool().await;
        upsert_account(&pool, "a1", Some("one@corp.example"), &[], "t")
            .await
            .unwrap();
        upsert_account(&pool, "a2", Some("two@gmail.example"), &[], "t")
            .await
            .unwrap();

        let mut m1 = mail("m1", "t1", 10);
        m1.subject = "From account 1".into();
        let mut m2 = mail("m1", "t1", 20);
        m2.subject = "From account 2".into();

        replace_all(&pool, "a1", &[m1], Some("h1"), "s1")
            .await
            .unwrap();
        replace_all(&pool, "a2", &[m2], Some("h2"), "s2")
            .await
            .unwrap();

        let rows = list_mails(&pool).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].account_id, "a2");
        assert_eq!(rows[0].account_email.as_deref(), Some("two@gmail.example"));
        assert_eq!(rows[0].mail.subject, "From account 2");
        assert_eq!(rows[1].account_id, "a1");
        assert_eq!(rows[1].account_email.as_deref(), Some("one@corp.example"));
        assert_eq!(rows[1].mail.subject, "From account 1");

        // Wiping a1 leaves a2's message and history id untouched.
        wipe_gmail_cache_for_account(&pool, "a1").await.unwrap();
        let rows = list_mails(&pool).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_id, "a2");
        assert_eq!(
            load_sync_value(&pool, "a1", HISTORY_ID_KEY).await.unwrap(),
            None
        );
        assert_eq!(
            load_sync_value(&pool, "a2", HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("h2")
        );
    }

    #[tokio::test]
    async fn migration_replace_apply_and_wipe_on_a_temp_db() {
        let (_d, pool) = pool().await;
        upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        assert!(list_mails(&pool).await.unwrap().is_empty());
        replace_all(
            &pool,
            "a1",
            &[mail("a", "t1", 1), mail("b", "t2", 2)],
            Some("100"),
            "n1",
        )
        .await
        .unwrap();
        let rows = list_mails(&pool).await.unwrap();
        assert_eq!(
            rows.iter().map(|m| m.mail.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert!(rows[0].mail.important && !rows[0].mail.starred);
        assert_eq!(
            load_sync_value(&pool, "a1", HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("100")
        );

        let mut renamed = mail("a", "t1", 5);
        renamed.subject = "New".into();
        apply_changes(&pool, "a1", &[renamed], &["b".to_string()], "120", "n2")
            .await
            .unwrap();
        let rows = list_mails(&pool).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].mail.subject.as_str(), rows[0].mail.date_ms),
            ("New", 5)
        );
        assert_eq!(
            load_sync_value(&pool, "a1", HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("120")
        );

        wipe_gmail_cache(&pool).await.unwrap();
        assert!(list_mails(&pool).await.unwrap().is_empty());
        assert_eq!(
            load_sync_value(&pool, "a1", HISTORY_ID_KEY).await.unwrap(),
            None
        );
        assert_eq!(
            load_sync_value(&pool, "a1", SYNCED_AT_KEY).await.unwrap(),
            None
        );
    }
}
