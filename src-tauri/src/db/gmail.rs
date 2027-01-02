//! Gmail cache: per-account recent inbox and sent messages with their text, plus
//! each account's incremental-sync history id, unfinished catch-up list and
//! synced-at time in `google_account_sync`.

use serde::{Deserialize, Serialize};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::db::google::save_sync_value_tx;
use crate::google::gmail::{AccountMail, ParsedMail};

pub const HISTORY_ID_KEY: &str = "gmail_history_id";
pub const SYNCED_AT_KEY: &str = "gmail_synced_at";
pub const CATCH_UP_KEY: &str = "gmail_catch_up";

/// Unfinished Gmail read stored in `google_account_sync` under `CATCH_UP_KEY`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUp {
    /// History id captured before reading started; promoted to `HISTORY_ID_KEY`
    /// once `ids` becomes empty so later incremental syncs replay all changes.
    pub history_id: Option<String>,
    /// Message ids still to read, newest first.
    pub ids: Vec<String>,
}

/// Parse a saved catch-up JSON value. Malformed or empty entries return `None`.
pub fn parse_catch_up(raw: &str) -> Option<CatchUp> {
    let cu: CatchUp = serde_json::from_str(raw).ok()?;
    if cu.ids.is_empty() || cu.ids.iter().any(|id| id.is_empty()) {
        return None;
    }
    if cu.history_id.as_deref() == Some("") {
        return None;
    }
    Some(cu)
}

pub async fn load_catch_up(
    pool: &SqlitePool,
    account_id: &str,
) -> Result<Option<CatchUp>, sqlx::Error> {
    let raw = crate::db::google::load_sync_value(pool, account_id, CATCH_UP_KEY).await?;
    Ok(raw.as_deref().and_then(parse_catch_up))
}

pub async fn save_catch_up(
    pool: &SqlitePool,
    account_id: &str,
    catch_up: &CatchUp,
) -> Result<(), sqlx::Error> {
    let raw = serde_json::to_string(catch_up).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    crate::db::google::save_sync_value(pool, account_id, CATCH_UP_KEY, &raw).await
}

/// Begin a full catch-up: delete cached messages not in `keep_ids` and save
/// `catch_up` in one transaction.
pub async fn start_catch_up(
    pool: &SqlitePool,
    account_id: &str,
    keep_ids: &[String],
    catch_up: &CatchUp,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let ids_json = serde_json::to_string(keep_ids).unwrap_or_else(|_| "[]".to_string());
    sqlx::query(
        "DELETE FROM gmail_messages
         WHERE account_id = ?1 AND id NOT IN (SELECT value FROM json_each(?2))",
    )
    .bind(account_id)
    .bind(ids_json)
    .execute(&mut *tx)
    .await?;
    let raw = serde_json::to_string(catch_up).map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    save_sync_value_tx(&mut tx, account_id, CATCH_UP_KEY, &raw).await?;
    tx.commit().await
}

async fn upsert_mail(
    tx: &mut Transaction<'_, Sqlite>,
    account_id: &str,
    m: &ParsedMail,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO gmail_messages
           (account_id, id, thread_id, from_name, from_addr, subject, snippet, date_ms, category,
            important, starred, unread, in_inbox, sent, to_addrs, cc_addrs, list_mail,
            rfc_message_id, body_text, labels)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)
         ON CONFLICT(account_id, id) DO UPDATE SET
           thread_id = excluded.thread_id, from_name = excluded.from_name,
           from_addr = excluded.from_addr, subject = excluded.subject,
           snippet = excluded.snippet, date_ms = excluded.date_ms,
           category = excluded.category, important = excluded.important,
           starred = excluded.starred, unread = excluded.unread,
           in_inbox = excluded.in_inbox, sent = excluded.sent,
           to_addrs = excluded.to_addrs, cc_addrs = excluded.cc_addrs,
           list_mail = excluded.list_mail, rfc_message_id = excluded.rfc_message_id,
           body_text = excluded.body_text, labels = excluded.labels",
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
    .bind(m.unread)
    .bind(m.in_inbox)
    .bind(m.sent)
    .bind(&m.to_addrs)
    .bind(&m.cc_addrs)
    .bind(m.list_mail)
    .bind(&m.rfc_message_id)
    .bind(&m.body_text)
    .bind(&m.labels)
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
    sqlx::query("DELETE FROM google_account_sync WHERE account_id = ?1 AND key = ?2")
        .bind(account_id)
        .bind(CATCH_UP_KEY)
        .execute(&mut *tx)
        .await?;
    save_sync_value_tx(&mut tx, account_id, SYNCED_AT_KEY, synced_at).await?;
    tx.commit().await
}

/// Apply one catch-up batch in a single transaction: upsert `upserts`, delete
/// `deletes`, and save the shorter `remaining_ids`. When `remaining_ids` is
/// empty, also drop messages older than `cutoff_ms`, promote `history_id` to
/// `HISTORY_ID_KEY`, remove `CATCH_UP_KEY`, and set `SYNCED_AT_KEY`.
#[allow(clippy::too_many_arguments)]
pub async fn apply_catch_up_batch(
    pool: &SqlitePool,
    account_id: &str,
    upserts: &[ParsedMail],
    deletes: &[String],
    history_id: Option<&str>,
    remaining_ids: &[String],
    cutoff_ms: i64,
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
    if remaining_ids.is_empty() {
        sqlx::query("DELETE FROM gmail_messages WHERE account_id = ?1 AND date_ms < ?2")
            .bind(account_id)
            .bind(cutoff_ms)
            .execute(&mut *tx)
            .await?;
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
        sqlx::query("DELETE FROM google_account_sync WHERE account_id = ?1 AND key = ?2")
            .bind(account_id)
            .bind(CATCH_UP_KEY)
            .execute(&mut *tx)
            .await?;
        save_sync_value_tx(&mut tx, account_id, SYNCED_AT_KEY, synced_at).await?;
    } else {
        let raw = serde_json::to_string(&CatchUp {
            history_id: history_id.map(str::to_string),
            ids: remaining_ids.to_vec(),
        })
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
        save_sync_value_tx(&mut tx, account_id, CATCH_UP_KEY, &raw).await?;
    }
    tx.commit().await
}

/// After an incremental read for `account_id`: apply the changes, drop messages
/// older than `cutoff_ms` and advance its history id.
pub async fn apply_changes(
    pool: &SqlitePool,
    account_id: &str,
    upserts: &[ParsedMail],
    deletes: &[String],
    cutoff_ms: i64,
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
    sqlx::query("DELETE FROM gmail_messages WHERE account_id = ?1 AND date_ms < ?2")
        .bind(account_id)
        .bind(cutoff_ms)
        .execute(&mut *tx)
        .await?;
    save_sync_value_tx(&mut tx, account_id, HISTORY_ID_KEY, history_id).await?;
    sqlx::query("DELETE FROM google_account_sync WHERE account_id = ?1 AND key = ?2")
        .bind(account_id)
        .bind(CATCH_UP_KEY)
        .execute(&mut *tx)
        .await?;
    save_sync_value_tx(&mut tx, account_id, SYNCED_AT_KEY, synced_at).await?;
    tx.commit().await
}

/// Drop every cached Gmail message, history id, catch-up list and sync time across all accounts.
pub async fn wipe_gmail_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gmail_messages")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_account_sync WHERE key IN (?1, ?2, ?3)")
        .bind(HISTORY_ID_KEY)
        .bind(SYNCED_AT_KEY)
        .bind(CATCH_UP_KEY)
        .execute(&mut *tx)
        .await?;
    // Sorting keeps senders and subjects, so it goes with the mail.
    for sql in [
        "DELETE FROM mail_sort",
        "DELETE FROM mail_corrections",
        "DELETE FROM mail_sort_accounts",
    ] {
        sqlx::query(sql).execute(&mut *tx).await?;
    }
    tx.commit().await
}

/// Drop one account's cached Gmail messages, history id, catch-up list and sync time.
pub async fn wipe_gmail_cache_for_account(
    pool: &SqlitePool,
    account_id: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gmail_messages WHERE account_id = ?1")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM google_account_sync WHERE account_id = ?1 AND key IN (?2, ?3, ?4)")
        .bind(account_id)
        .bind(HISTORY_ID_KEY)
        .bind(SYNCED_AT_KEY)
        .bind(CATCH_UP_KEY)
        .execute(&mut *tx)
        .await?;
    for sql in [
        "DELETE FROM mail_sort WHERE account_id = ?1",
        "DELETE FROM mail_sort_accounts WHERE account_id = ?1",
    ] {
        sqlx::query(sql).bind(account_id).execute(&mut *tx).await?;
    }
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
    unread: bool,
    in_inbox: bool,
    sent: bool,
    to_addrs: String,
    cc_addrs: String,
    list_mail: bool,
    rfc_message_id: Option<String>,
    labels: String,
    body_text: Option<String>,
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
            unread: r.unread,
            in_inbox: r.in_inbox,
            sent: r.sent,
            to_addrs: r.to_addrs,
            cc_addrs: r.cc_addrs,
            list_mail: r.list_mail,
            rfc_message_id: r.rfc_message_id,
            body_text: r.body_text,
            labels: r.labels,
        },
    }
}

/// `body` is the expression read as `body_text`: only the reader needs the text.
fn select_sql(body: &str, tail: &str) -> String {
    format!(
        "SELECT m.account_id, NULLIF(a.email, '') AS account_email,
                m.id, m.thread_id, m.from_name, m.from_addr, m.subject, m.snippet, m.date_ms,
                m.category, m.important, m.starred, m.unread, m.in_inbox, m.sent,
                m.to_addrs, m.cc_addrs, m.list_mail, m.rfc_message_id, m.labels, {body} AS body_text
         FROM gmail_messages m
         LEFT JOIN google_accounts a ON a.id = m.account_id
         {tail}"
    )
}

async fn fetch_mails(pool: &SqlitePool, filter: &str) -> Result<Vec<AccountMail>, sqlx::Error> {
    let sql = select_sql(
        "NULL",
        &format!("{filter} ORDER BY m.date_ms DESC, m.account_id, m.id"),
    );
    let rows: Vec<MailRow> = sqlx::query_as(&sql).fetch_all(pool).await?;
    Ok(rows.into_iter().map(into_account_mail).collect())
}

/// Unread inbox messages (what the Inbox screen shows), without their text.
pub async fn list_mails(pool: &SqlitePool) -> Result<Vec<AccountMail>, sqlx::Error> {
    fetch_mails(pool, "WHERE m.unread = 1 AND m.in_inbox = 1").await
}

/// Every cached message, without its text.
pub async fn list_cached(pool: &SqlitePool) -> Result<Vec<AccountMail>, sqlx::Error> {
    fetch_mails(pool, "").await
}

/// One account's cached messages of a thread with their text, oldest first.
pub async fn load_thread(
    pool: &SqlitePool,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<ParsedMail>, sqlx::Error> {
    let sql = select_sql(
        "m.body_text",
        "WHERE m.account_id = ?1 AND m.thread_id = ?2 ORDER BY m.date_ms, m.id",
    );
    let rows: Vec<MailRow> = sqlx::query_as(&sql)
        .bind(account_id)
        .bind(thread_id)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| into_account_mail(r).mail)
        .collect())
}

/// Escape LIKE metacharacters using `\` as the escape character.
pub(crate) fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Search cached mail (read, unread, and sent) across subject, sender, and text.
/// Every word in `words` must match (case-insensitive SQLite LIKE with escaping).
/// Returns newest messages first, capped at `limit`.
pub async fn search_mails(
    pool: &SqlitePool,
    words: &[String],
    account_id: Option<&str>,
    limit: i64,
) -> Result<Vec<AccountMail>, sqlx::Error> {
    let mut clauses = Vec::new();
    let mut binds: Vec<String> = Vec::new();
    if let Some(aid) = account_id {
        binds.push(aid.to_string());
        clauses.push(format!("m.account_id = ?{}", binds.len()));
    }
    for word in words {
        let pattern = format!("%{}%", escape_like(word));
        binds.push(pattern);
        let idx = binds.len();
        clauses.push(format!(
            "(COALESCE(m.subject, '') || ' ' || COALESCE(m.from_name, '') || ' ' || COALESCE(m.from_addr, '') || ' ' || COALESCE(NULLIF(m.body_text, ''), m.snippet, '')) LIKE ?{idx} ESCAPE '\\'"
        ));
    }
    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let limit_idx = binds.len() + 1;
    let tail =
        format!("{where_clause} ORDER BY m.date_ms DESC, m.account_id, m.id LIMIT ?{limit_idx}");
    let sql = select_sql("m.body_text", &tail);
    let mut q = sqlx::query_as::<_, MailRow>(&sql);
    for b in binds {
        q = q.bind(b);
    }
    q = q.bind(limit.clamp(1, 20));
    let rows = q.fetch_all(pool).await?;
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
            unread: true,
            in_inbox: true,
            ..Default::default()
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

        // Wiping a1 leaves a2's message, history id and catch-up untouched.
        save_catch_up(
            &pool,
            "a1",
            &CatchUp {
                history_id: Some("h1".into()),
                ids: vec!["x1".into()],
            },
        )
        .await
        .unwrap();
        save_catch_up(
            &pool,
            "a2",
            &CatchUp {
                history_id: Some("h2".into()),
                ids: vec!["x2".into()],
            },
        )
        .await
        .unwrap();
        wipe_gmail_cache_for_account(&pool, "a1").await.unwrap();
        let rows = list_mails(&pool).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].account_id, "a2");
        assert_eq!(
            load_sync_value(&pool, "a1", HISTORY_ID_KEY).await.unwrap(),
            None
        );
        assert_eq!(
            load_sync_value(&pool, "a1", CATCH_UP_KEY).await.unwrap(),
            None
        );
        assert_eq!(
            load_sync_value(&pool, "a2", HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("h2")
        );
        assert!(load_catch_up(&pool, "a2").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn the_inbox_query_hides_read_and_sent_mail_and_old_mail_is_pruned() {
        let (_d, pool) = pool().await;
        upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let mut read = mail("read", "t1", 200);
        read.unread = false;
        read.body_text = Some("the text".into());
        let mut sent = mail("sent", "t1", 300);
        (sent.in_inbox, sent.sent) = (false, true);
        sent.to_addrs = "ada@x.example".into();
        replace_all(
            &pool,
            "a1",
            &[mail("new", "t1", 100), read.clone(), sent],
            Some("1"),
            "n",
        )
        .await
        .unwrap();

        let ids = |mails: Vec<AccountMail>| {
            mails
                .into_iter()
                .map(|m| (m.mail.id, m.mail.body_text))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(list_mails(&pool).await.unwrap()),
            [("new".into(), None)]
        );
        assert_eq!(list_cached(&pool).await.unwrap().len(), 3);
        let thread = load_thread(&pool, "a1", "t1").await.unwrap();
        assert_eq!(
            thread.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["new", "read", "sent"]
        );
        assert_eq!(thread[1], read);
        assert!(load_thread(&pool, "a2", "t1").await.unwrap().is_empty());

        apply_changes(&pool, "a1", &[], &[], 200, "2", "n")
            .await
            .unwrap();
        assert_eq!(list_cached(&pool).await.unwrap().len(), 2);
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
        apply_changes(&pool, "a1", &[renamed], &["b".to_string()], 0, "120", "n2")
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

        save_catch_up(
            &pool,
            "a1",
            &CatchUp {
                history_id: Some("120".into()),
                ids: vec!["pending".into()],
            },
        )
        .await
        .unwrap();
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
        assert_eq!(
            load_sync_value(&pool, "a1", CATCH_UP_KEY).await.unwrap(),
            None
        );
    }

    #[test]
    fn malformed_catch_up_is_ignored() {
        assert_eq!(parse_catch_up("not json"), None);
        assert_eq!(parse_catch_up(r#"{"historyId":123,"ids":["a"]}"#), None);
        assert_eq!(parse_catch_up(r#"{"historyId":"1","ids":[]}"#), None);
        assert_eq!(parse_catch_up(r#"{"historyId":"1","ids":[""]}"#), None);
        assert_eq!(parse_catch_up(r#"{"historyId":"","ids":["a"]}"#), None);
        assert_eq!(
            parse_catch_up(r#"{"historyId":"100","ids":["a","b"]}"#),
            Some(CatchUp {
                history_id: Some("100".into()),
                ids: vec!["a".into(), "b".into()],
            })
        );
        assert_eq!(
            parse_catch_up(r#"{"historyId":null,"ids":["a"]}"#),
            Some(CatchUp {
                history_id: None,
                ids: vec!["a".into()],
            })
        );
    }

    #[tokio::test]
    async fn search_mails_escapes_like_matches_all_words_newest_first_and_limits() {
        let (_d, pool) = pool().await;
        upsert_account(&pool, "a1", Some("one@corp.example"), &[], "t")
            .await
            .unwrap();
        upsert_account(&pool, "a2", Some("two@corp.example"), &[], "t")
            .await
            .unwrap();

        let mut m1 = mail("m1", "t1", 10);
        m1.unread = false;
        m1.subject = "100% discount_plan".into();
        m1.body_text = Some("path C:\\temp alpha beta".into());

        let mut m2 = mail("m2", "t2", 20);
        m2.unread = false;
        m2.subject = "1000 discountXplan".into();
        m2.body_text = Some("alpha only".into());

        let mut m3 = mail("m3", "t3", 30);
        m3.subject = "alpha beta invoice".into();
        m3.from_name = Some("Zed".into());

        replace_all(&pool, "a1", &[m1, m2], Some("1"), "s1")
            .await
            .unwrap();
        replace_all(&pool, "a2", &[m3], Some("1"), "s2")
            .await
            .unwrap();

        // `%` and `_` are escaped, not wildcards.
        let pct = search_mails(&pool, &["100%".into()], None, 10)
            .await
            .unwrap();
        assert_eq!(pct.len(), 1);
        assert_eq!(pct[0].mail.id, "m1");

        let under = search_mails(&pool, &["discount_plan".into()], None, 10)
            .await
            .unwrap();
        assert_eq!(under.len(), 1);
        assert_eq!(under[0].mail.id, "m1");

        let slash = search_mails(&pool, &["C:\\temp".into()], None, 10)
            .await
            .unwrap();
        assert_eq!(slash.len(), 1);
        assert_eq!(slash[0].mail.id, "m1");

        // Every word must match, newest first.
        let both = search_mails(&pool, &["alpha".into(), "beta".into()], None, 10)
            .await
            .unwrap();
        assert_eq!(
            both.iter().map(|r| r.mail.id.as_str()).collect::<Vec<_>>(),
            ["m3", "m1"]
        );

        // Account filter and limit.
        let filtered = search_mails(&pool, &["alpha".into()], Some("a1"), 1)
            .await
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].mail.id, "m2");
    }
}
