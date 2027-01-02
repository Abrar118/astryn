//! Storage for the local assistant.

use std::collections::HashSet;

use serde::Serialize;
use sqlx::SqlitePool;

const MAX_MEMORIES: i64 = 50;
const MAX_SEARCH_WORDS: usize = 8;
const SEARCH_SNIPPET_CHARS: usize = 400;

const TABLES: [&str; 10] = [
    "assistant_triage",
    "assistant_labels",
    "assistant_reminders",
    "assistant_memories",
    "assistant_messages",
    "assistant_channels",
    "assistant_approvals",
    "assistant_briefs",
    "assistant_projects",
    "assistant_sessions",
];

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TriageRow {
    pub item_key: String,
    pub version: String,
    pub priority: String,
    pub reason: String,
    pub suggested_action: String,
    pub model: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LabelRow {
    pub item_key: String,
    pub version: String,
    pub urgent: bool,
    pub model_priority: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LabelStats {
    pub labelled: i64,
    pub missed_urgent: i64,
    pub false_alarms: i64,
    pub unscored: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReminderRow {
    pub id: i64,
    pub text: String,
    pub due_at: String,
    pub notified_at: Option<String>,
    pub done_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRow {
    pub id: i64,
    pub text: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MessageRow {
    pub id: i64,
    pub role: String,
    pub content: String,
    pub created_at: String,
    /// The steps behind an answer, stored as JSON text.
    #[serde(serialize_with = "as_json")]
    pub activity: Option<String>,
    pub context_used: Option<i64>,
    pub context_max: Option<i64>,
}

fn as_json<S: serde::Serializer>(text: &Option<String>, out: S) -> Result<S::Ok, S::Error> {
    text.as_deref()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        .serialize(out)
}

/// What is saved beside an answer's text.
#[derive(Debug, Default)]
pub struct Activity {
    pub steps: Option<String>,
    pub context_used: Option<i64>,
    pub context_max: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FoundMessage {
    pub channel: String,
    pub role: String,
    pub date: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRow {
    pub id: i64,
    pub kind: String,
    pub payload: String,
    pub summary: String,
    pub status: String,
    pub result: Option<String>,
    pub created_at: String,
    pub decided_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BriefRow {
    pub day: String,
    pub content: String,
    pub by_model: bool,
    pub created_at: String,
}

pub async fn save_triage(pool: &SqlitePool, rows: &[TriageRow]) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for r in rows {
        sqlx::query(
            "INSERT INTO assistant_triage
               (item_key, version, priority, reason, suggested_action, model, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(item_key) DO UPDATE SET
               version = excluded.version,
               priority = excluded.priority,
               reason = excluded.reason,
               suggested_action = excluded.suggested_action,
               model = excluded.model,
               created_at = excluded.created_at",
        )
        .bind(&r.item_key)
        .bind(&r.version)
        .bind(&r.priority)
        .bind(&r.reason)
        .bind(&r.suggested_action)
        .bind(&r.model)
        .bind(&r.created_at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

pub async fn load_triage(pool: &SqlitePool) -> Result<Vec<TriageRow>, sqlx::Error> {
    sqlx::query_as::<_, TriageRow>(
        "SELECT item_key, version, priority, reason, suggested_action, model, created_at
         FROM assistant_triage
         ORDER BY item_key ASC",
    )
    .fetch_all(pool)
    .await
}

/// Deletes triage rows whose key is not in `keep_keys`.
/// Reads existing keys and deletes one by one in a transaction to avoid SQL variable limits.
pub async fn prune_triage(pool: &SqlitePool, keep_keys: &[String]) -> Result<(), sqlx::Error> {
    let keep: HashSet<&str> = keep_keys.iter().map(String::as_str).collect();
    let mut tx = pool.begin().await?;
    let existing: Vec<String> = sqlx::query_scalar("SELECT item_key FROM assistant_triage")
        .fetch_all(&mut *tx)
        .await?;
    for key in existing {
        if !keep.contains(key.as_str()) {
            sqlx::query("DELETE FROM assistant_triage WHERE item_key = ?1")
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await
}

pub async fn save_label(
    pool: &SqlitePool,
    item_key: &str,
    version: &str,
    urgent: bool,
    now: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO assistant_labels (item_key, version, urgent, model_priority, created_at)
         VALUES (
           ?1,
           ?2,
           ?3,
           (SELECT priority FROM assistant_triage WHERE item_key = ?1 AND version = ?2),
           ?4
         )
         ON CONFLICT(item_key) DO UPDATE SET
           version = excluded.version,
           urgent = excluded.urgent,
           model_priority = excluded.model_priority,
           created_at = excluded.created_at",
    )
    .bind(item_key)
    .bind(version)
    .bind(urgent)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn load_labels(pool: &SqlitePool) -> Result<Vec<LabelRow>, sqlx::Error> {
    sqlx::query_as::<_, LabelRow>(
        "SELECT item_key, version, urgent, model_priority, created_at
         FROM assistant_labels
         ORDER BY item_key ASC",
    )
    .fetch_all(pool)
    .await
}

pub async fn label_stats(pool: &SqlitePool) -> Result<LabelStats, sqlx::Error> {
    sqlx::query_as::<_, LabelStats>(
        "SELECT
           COUNT(*) AS labelled,
           COALESCE(SUM(CASE WHEN model_priority IS NOT NULL AND urgent = 1 AND model_priority != 'urgent' THEN 1 ELSE 0 END), 0) AS missed_urgent,
           COALESCE(SUM(CASE WHEN model_priority IS NOT NULL AND urgent = 0 AND model_priority = 'urgent' THEN 1 ELSE 0 END), 0) AS false_alarms,
           COALESCE(SUM(CASE WHEN model_priority IS NULL THEN 1 ELSE 0 END), 0) AS unscored
         FROM assistant_labels",
    )
    .fetch_one(pool)
    .await
}

pub async fn add_reminder(
    pool: &SqlitePool,
    text: &str,
    due_at: &str,
    now: &str,
) -> Result<i64, sqlx::Error> {
    let res = sqlx::query(
        "INSERT INTO assistant_reminders (text, due_at, created_at)
         VALUES (?1, ?2, ?3)",
    )
    .bind(text)
    .bind(due_at)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(res.last_insert_rowid())
}

pub async fn list_reminders(pool: &SqlitePool) -> Result<Vec<ReminderRow>, sqlx::Error> {
    sqlx::query_as::<_, ReminderRow>(
        "SELECT id, text, due_at, notified_at, done_at, created_at
         FROM assistant_reminders
         WHERE done_at IS NULL
         ORDER BY due_at ASC, id ASC",
    )
    .fetch_all(pool)
    .await
}

pub async fn get_reminder(pool: &SqlitePool, id: i64) -> Result<Option<ReminderRow>, sqlx::Error> {
    sqlx::query_as::<_, ReminderRow>(
        "SELECT id, text, due_at, notified_at, done_at, created_at
         FROM assistant_reminders
         WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn claim_due_reminders(
    pool: &SqlitePool,
    now: &str,
) -> Result<Vec<ReminderRow>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let mut rows = sqlx::query_as::<_, ReminderRow>(
        "UPDATE assistant_reminders
         SET notified_at = ?1
         WHERE notified_at IS NULL AND done_at IS NULL AND due_at <= ?1
         RETURNING id, text, due_at, notified_at, done_at, created_at",
    )
    .bind(now)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    rows.sort_by(|a, b| a.due_at.cmp(&b.due_at).then_with(|| a.id.cmp(&b.id)));
    Ok(rows)
}

pub async fn complete_reminder(pool: &SqlitePool, id: i64, now: &str) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE assistant_reminders
         SET done_at = ?1
         WHERE id = ?2 AND done_at IS NULL",
    )
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// The latest completed reminders, newest first.
pub async fn list_done_reminders(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<ReminderRow>, sqlx::Error> {
    sqlx::query_as::<_, ReminderRow>(
        "SELECT id, text, due_at, notified_at, done_at, created_at
         FROM assistant_reminders
         WHERE done_at IS NOT NULL
         ORDER BY done_at DESC, id DESC
         LIMIT ?1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Marks a completed reminder not done. One still ahead alerts again; one
/// that has passed returns to the list without alerting at once.
pub async fn reopen_reminder(pool: &SqlitePool, id: i64, now: &str) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE assistant_reminders
         SET done_at = NULL,
             notified_at = CASE WHEN due_at > ?1 THEN NULL ELSE COALESCE(notified_at, ?1) END
         WHERE id = ?2 AND done_at IS NOT NULL",
    )
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

pub async fn delete_reminder(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    let res = sqlx::query("DELETE FROM assistant_reminders WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() == 1)
}

/// Inserts a memory unless 50 already exist, checking the count in the same SQL statement.
pub async fn add_memory(
    pool: &SqlitePool,
    text: &str,
    now: &str,
) -> Result<Option<i64>, sqlx::Error> {
    let res = sqlx::query(
        "INSERT INTO assistant_memories (text, created_at)
         SELECT ?1, ?2
         WHERE (SELECT COUNT(*) FROM assistant_memories) < ?3",
    )
    .bind(text)
    .bind(now)
    .bind(MAX_MEMORIES)
    .execute(pool)
    .await?;
    if res.rows_affected() == 1 {
        Ok(Some(res.last_insert_rowid()))
    } else {
        Ok(None)
    }
}

pub async fn list_memories(pool: &SqlitePool) -> Result<Vec<MemoryRow>, sqlx::Error> {
    sqlx::query_as::<_, MemoryRow>(
        "SELECT id, text, created_at
         FROM assistant_memories
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(pool)
    .await
}

pub async fn delete_memory(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    let res = sqlx::query("DELETE FROM assistant_memories WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() == 1)
}

pub async fn add_message(
    pool: &SqlitePool,
    channel_id: i64,
    role: &str,
    content: &str,
    now: &str,
) -> Result<i64, sqlx::Error> {
    let res = sqlx::query(
        "INSERT INTO assistant_messages (channel_id, role, content, created_at)
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(channel_id)
    .bind(role)
    .bind(content)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(res.last_insert_rowid())
}

/// Inserts a user message and its assistant answer in one transaction if `channel_id`
/// still exists, returning the answer's id (or `None` if the channel is gone).
pub async fn add_exchange(
    pool: &SqlitePool,
    channel_id: i64,
    user_text: &str,
    user_at: &str,
    answer: &str,
    answer_at: &str,
    activity: &Activity,
) -> Result<Option<i64>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // The write comes first: a read first could lose the answer to another writer.
    let asked = sqlx::query(
        "INSERT INTO assistant_messages (channel_id, role, content, created_at)
         SELECT id, 'user', ?2, ?3 FROM assistant_channels WHERE id = ?1",
    )
    .bind(channel_id)
    .bind(user_text)
    .bind(user_at)
    .execute(&mut *tx)
    .await?;
    if asked.rows_affected() == 0 {
        return Ok(None);
    }
    let res = sqlx::query(
        "INSERT INTO assistant_messages
           (channel_id, role, content, created_at, activity, context_used, context_max)
         VALUES (?1, 'assistant', ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(channel_id)
    .bind(answer)
    .bind(answer_at)
    .bind(&activity.steps)
    .bind(activity.context_used)
    .bind(activity.context_max)
    .execute(&mut *tx)
    .await?;
    let answer_id = res.last_insert_rowid();
    tx.commit().await?;
    Ok(Some(answer_id))
}

/// Returns the newest `limit` messages in `channel_id`, ordered oldest first.
pub async fn list_messages(
    pool: &SqlitePool,
    channel_id: i64,
    limit: i64,
) -> Result<Vec<MessageRow>, sqlx::Error> {
    sqlx::query_as::<_, MessageRow>(
        "SELECT id, role, content, created_at, activity, context_used, context_max
         FROM (
           SELECT id, role, content, created_at, activity, context_used, context_max
           FROM assistant_messages
           WHERE channel_id = ?1
           ORDER BY id DESC
           LIMIT ?2
         )
         ORDER BY id ASC",
    )
    .bind(channel_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// The channel's newest messages for the prompt, at most `limit`. Older ones
/// drop `step` at a time, so the first one stays the same for several turns.
pub async fn prompt_history(
    pool: &SqlitePool,
    channel_id: i64,
    limit: i64,
    step: i64,
) -> Result<Vec<MessageRow>, sqlx::Error> {
    sqlx::query_as::<_, MessageRow>(
        "SELECT id, role, content, created_at, activity, context_used, context_max
         FROM assistant_messages
         WHERE channel_id = ?1
         ORDER BY id ASC
         LIMIT -1 OFFSET (
           SELECT (MAX(COUNT(*) - ?2, 0) + ?3 - 1) / ?3 * ?3
           FROM assistant_messages
           WHERE channel_id = ?1
         )",
    )
    .bind(channel_id)
    .bind(limit)
    .bind(step)
    .fetch_all(pool)
    .await
}

pub async fn clear_messages(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM assistant_messages")
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE assistant_channels SET read_message_id = 0")
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

fn snippet_around(content: &str, words_lower: &[String]) -> String {
    let total = content.chars().count();
    if total <= SEARCH_SNIPPET_CHARS {
        return content.to_string();
    }
    let lower = content.to_lowercase();
    let target = words_lower
        .iter()
        .filter_map(|w| lower.find(w.as_str()))
        .min()
        .map(|byte_pos| lower[..byte_pos].chars().count())
        .unwrap_or(0)
        .min(total);
    let half = SEARCH_SNIPPET_CHARS / 2;
    let mut start = target.saturating_sub(half);
    let end = (start + SEARCH_SNIPPET_CHARS).min(total);
    if end - start < SEARCH_SNIPPET_CHARS {
        start = end.saturating_sub(SEARCH_SNIPPET_CHARS);
    }
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < total { "…" } else { "" };
    let slice: String = content.chars().skip(start).take(end - start).collect();
    format!("{prefix}{slice}{suffix}")
}

/// Searches messages across all channels, newest first. Every whitespace-separated
/// word (up to 8) must appear as a case-insensitive substring.
pub async fn search_messages(
    pool: &SqlitePool,
    query: &str,
    limit: i64,
) -> Result<Vec<FoundMessage>, sqlx::Error> {
    let words: Vec<String> = query
        .split_whitespace()
        .take(MAX_SEARCH_WORDS)
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let clauses = (0..words.len())
        .map(|i| format!("instr(lower(m.content), ?{}) > 0", i + 1))
        .collect::<Vec<_>>()
        .join(" AND ");
    let limit_param = words.len() + 1;
    let sql = format!(
        "SELECT c.name, m.role, m.created_at, m.content
         FROM assistant_messages m
         JOIN assistant_channels c ON c.id = m.channel_id
         WHERE {clauses}
         ORDER BY m.created_at DESC, m.id DESC
         LIMIT ?{limit_param}"
    );
    let mut q = sqlx::query_as::<_, (String, String, String, String)>(&sql);
    for word in &words {
        q = q.bind(word);
    }
    let rows = q.bind(limit.max(0)).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|(channel, role, date, content)| FoundMessage {
            channel,
            role,
            date,
            text: snippet_around(&content, &words),
        })
        .collect())
}

pub async fn add_approval(
    pool: &SqlitePool,
    kind: &str,
    payload: &str,
    summary: &str,
    now: &str,
) -> Result<i64, sqlx::Error> {
    let res = sqlx::query(
        "INSERT INTO assistant_approvals (kind, payload, summary, created_at)
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(kind)
    .bind(payload)
    .bind(summary)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(res.last_insert_rowid())
}

/// Lists up to `limit` approvals with pending rows first, then newest first.
pub async fn list_approvals(
    pool: &SqlitePool,
    limit: i64,
) -> Result<Vec<ApprovalRow>, sqlx::Error> {
    sqlx::query_as::<_, ApprovalRow>(
        "SELECT id, kind, payload, summary, status, result, created_at, decided_at
         FROM assistant_approvals
         ORDER BY (status = 'pending') DESC, id DESC
         LIMIT ?1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn get_approval(pool: &SqlitePool, id: i64) -> Result<Option<ApprovalRow>, sqlx::Error> {
    sqlx::query_as::<_, ApprovalRow>(
        "SELECT id, kind, payload, summary, status, result, created_at, decided_at
         FROM assistant_approvals
         WHERE id = ?1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn claim_approval(pool: &SqlitePool, id: i64, now: &str) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE assistant_approvals
         SET status = 'running', decided_at = ?1
         WHERE id = ?2 AND status = 'pending'",
    )
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

pub async fn reject_approval(pool: &SqlitePool, id: i64, now: &str) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE assistant_approvals
         SET status = 'rejected', decided_at = ?1
         WHERE id = ?2 AND status = 'pending'",
    )
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

pub async fn finish_approval(
    pool: &SqlitePool,
    id: i64,
    ok: bool,
    result: &str,
) -> Result<(), sqlx::Error> {
    let status = if ok { "done" } else { "failed" };
    sqlx::query(
        "UPDATE assistant_approvals
         SET status = ?1, result = ?2
         WHERE id = ?3 AND status = 'running'",
    )
    .bind(status)
    .bind(result)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks every in-flight approval as failed at startup; never reverts to pending.
pub async fn fail_running(pool: &SqlitePool, note: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assistant_approvals
         SET status = 'failed', result = ?1
         WHERE status = 'running'",
    )
    .bind(note)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn save_brief(
    pool: &SqlitePool,
    day: &str,
    content: &str,
    by_model: bool,
    now: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO assistant_briefs (day, content, by_model, created_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(day) DO UPDATE SET
           content = excluded.content,
           by_model = excluded.by_model,
           created_at = excluded.created_at",
    )
    .bind(day)
    .bind(content)
    .bind(by_model)
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn latest_brief(pool: &SqlitePool) -> Result<Option<BriefRow>, sqlx::Error> {
    sqlx::query_as::<_, BriefRow>(
        "SELECT day, content, by_model, created_at
         FROM assistant_briefs
         ORDER BY day DESC
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await
}

/// Deletes every row across all assistant tables in one transaction.
pub async fn wipe(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for table in TABLES {
        sqlx::query(&format!("DELETE FROM {table}"))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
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

    fn triage(key: &str, version: &str, priority: &str) -> TriageRow {
        TriageRow {
            item_key: key.into(),
            version: version.into(),
            priority: priority.into(),
            reason: "reason".into(),
            suggested_action: "action".into(),
            model: "local".into(),
            created_at: "2026-12-30T09:00:00Z".into(),
        }
    }

    #[tokio::test]
    async fn prompt_history_drops_old_messages_in_steps() {
        let (_d, pool) = pool().await;
        let main = crate::assistant::channels::MAIN_ID;
        let mut firsts = Vec::new();
        for i in 1..=16 {
            add_message(&pool, main, "user", &i.to_string(), "2026-12-30T09:00:00Z")
                .await
                .unwrap();
            let rows = prompt_history(&pool, main, 10, 4).await.unwrap();
            assert!(rows.len() <= 10 && rows.len() >= i.min(7));
            firsts.push(rows[0].content.clone());
        }
        assert_eq!(firsts[10..].join(","), "5,5,5,5,9,9");
    }

    #[tokio::test]
    async fn label_stats_counts_all_four_cases() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        assert_eq!(
            label_stats(&pool).await.unwrap(),
            LabelStats {
                labelled: 0,
                missed_urgent: 0,
                false_alarms: 0,
                unscored: 0,
            }
        );

        save_triage(
            &pool,
            &[
                triage("tp", "v1", "urgent"),
                triage("tn", "v1", "later"),
                triage("missed", "v1", "today"),
                triage("false_alarm", "v1", "urgent"),
            ],
        )
        .await
        .unwrap();

        save_label(&pool, "tp", "v1", true, now).await.unwrap();
        save_label(&pool, "tn", "v1", false, now).await.unwrap();
        save_label(&pool, "missed", "v1", true, now).await.unwrap();
        save_label(&pool, "false_alarm", "v1", false, now)
            .await
            .unwrap();
        save_label(&pool, "unscored_urgent", "v1", true, now)
            .await
            .unwrap();
        save_label(&pool, "unscored_not_urgent", "v1", false, now)
            .await
            .unwrap();

        assert_eq!(
            label_stats(&pool).await.unwrap(),
            LabelStats {
                labelled: 6,
                missed_urgent: 1,
                false_alarms: 1,
                unscored: 2,
            }
        );
    }

    #[tokio::test]
    async fn label_keeps_old_model_priority_when_triage_changes_later() {
        let (_d, pool) = pool().await;
        save_triage(&pool, &[triage("k1", "v1", "later")])
            .await
            .unwrap();
        save_label(&pool, "k1", "v1", true, "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        save_triage(&pool, &[triage("k1", "v1", "urgent")])
            .await
            .unwrap();

        let priority: Option<String> =
            sqlx::query_scalar("SELECT model_priority FROM assistant_labels WHERE item_key = 'k1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(priority.as_deref(), Some("later"));
        assert_eq!(label_stats(&pool).await.unwrap().missed_urgent, 1);
    }

    #[tokio::test]
    async fn label_with_different_version_is_unscored() {
        let (_d, pool) = pool().await;
        save_triage(&pool, &[triage("k1", "v1", "urgent")])
            .await
            .unwrap();
        save_label(&pool, "k1", "v2", false, "2026-12-30T09:00:00Z")
            .await
            .unwrap();

        assert_eq!(
            load_labels(&pool).await.unwrap(),
            vec![LabelRow {
                item_key: "k1".into(),
                version: "v2".into(),
                urgent: false,
                model_priority: None,
                created_at: "2026-12-30T09:00:00Z".into(),
            }]
        );
        assert_eq!(
            label_stats(&pool).await.unwrap(),
            LabelStats {
                labelled: 1,
                missed_urgent: 0,
                false_alarms: 0,
                unscored: 1,
            }
        );
    }

    #[tokio::test]
    async fn prune_triage_removes_only_unlisted_keys() {
        let (_d, pool) = pool().await;
        save_triage(
            &pool,
            &[triage("a", "v1", "today"), triage("b", "v1", "later")],
        )
        .await
        .unwrap();
        prune_triage(&pool, &["b".to_string()]).await.unwrap();
        let rows = load_triage(&pool).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].item_key, "b");
    }

    #[tokio::test]
    async fn due_reminder_is_claimed_once_and_done_reminder_is_never_claimed() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T10:00:00Z";
        let due_id = add_reminder(&pool, "due", "2026-12-30T09:30:00Z", now)
            .await
            .unwrap();
        let future_id = add_reminder(&pool, "future", "2026-12-30T11:00:00Z", now)
            .await
            .unwrap();
        let done_id = add_reminder(&pool, "done", "2026-12-30T09:00:00Z", now)
            .await
            .unwrap();
        assert!(complete_reminder(&pool, done_id, now).await.unwrap());
        assert!(!complete_reminder(&pool, done_id, now).await.unwrap());

        let listed = list_reminders(&pool).await.unwrap();
        assert_eq!(
            listed.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![due_id, future_id]
        );

        let claimed = claim_due_reminders(&pool, now).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, due_id);
        assert_eq!(claimed[0].notified_at.as_deref(), Some(now));

        assert!(claim_due_reminders(&pool, now).await.unwrap().is_empty());
        assert!(delete_reminder(&pool, future_id).await.unwrap());
    }

    #[tokio::test]
    async fn memories_are_capped_at_fifty() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        for i in 0..50 {
            let id = add_memory(&pool, &format!("mem {i}"), now).await.unwrap();
            assert!(id.is_some(), "expected insert {i} to succeed");
        }
        assert_eq!(add_memory(&pool, "mem 50", now).await.unwrap(), None);
        let memories = list_memories(&pool).await.unwrap();
        assert_eq!(memories.len(), 50);
        assert!(delete_memory(&pool, memories[0].id).await.unwrap());
        assert!(add_memory(&pool, "mem 51", now).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn messages_return_newest_limit_oldest_first() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        for i in 1..=5 {
            add_message(&pool, 1, "user", &format!("m{i}"), now)
                .await
                .unwrap();
        }
        let msgs = list_messages(&pool, 1, 3).await.unwrap();
        assert_eq!(
            msgs.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
            vec!["m3", "m4", "m5"]
        );
        clear_messages(&pool).await.unwrap();
        assert!(list_messages(&pool, 1, 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn add_exchange_on_deleted_channel_stores_nothing() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        let ch = crate::assistant::channels::create(&pool, "Temp", "", now)
            .await
            .unwrap();
        crate::assistant::channels::delete(&pool, ch.id)
            .await
            .unwrap();

        let saved = add_exchange(&pool, ch.id, "hi", now, "hello", now, &Activity::default())
            .await
            .unwrap();
        assert_eq!(saved, None);
        assert!(list_messages(&pool, ch.id, 10).await.unwrap().is_empty());
        assert!(list_messages(&pool, 1, 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn search_messages_handles_empty_word_cap_and_multibyte_snippet() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        crate::assistant::channels::ensure_main(&pool)
            .await
            .unwrap();
        assert!(search_messages(&pool, "   \t\n ", 15)
            .await
            .unwrap()
            .is_empty());

        let long_bangla = format!("{}বাংলা %_' শেষ", "ক".repeat(500));
        add_message(&pool, 1, "user", &long_bangla, now)
            .await
            .unwrap();
        let found = search_messages(&pool, "বাংলা %_'", 15).await.unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].text.starts_with('…'));
        assert!(!found[0].text.ends_with('…'));
        assert!(found[0].text.contains("বাংলা %_'"));
        assert_eq!(found[0].text.chars().count(), SEARCH_SNIPPET_CHARS + 1);

        // Words beyond the 8th are ignored.
        add_message(&pool, 1, "user", "w1 w2 w3 w4 w5 w6 w7 w8", now)
            .await
            .unwrap();
        let capped = search_messages(&pool, "w1 w2 w3 w4 w5 w6 w7 w8 w9", 15)
            .await
            .unwrap();
        assert_eq!(capped.len(), 1);
        assert_eq!(capped[0].text, "w1 w2 w3 w4 w5 w6 w7 w8");
    }

    #[tokio::test]
    async fn concurrent_claim_approval_gives_exactly_one_true() {
        let (_d, pool) = pool().await;
        let id = add_approval(&pool, "kind", "{}", "summary", "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        let (a, b) = tokio::join!(
            claim_approval(&pool, id, "2026-12-30T09:01:00Z"),
            claim_approval(&pool, id, "2026-12-30T09:01:01Z"),
        );
        let wins = [a.unwrap(), b.unwrap()].into_iter().filter(|&x| x).count();
        assert_eq!(wins, 1);
        let row = get_approval(&pool, id).await.unwrap().unwrap();
        assert_eq!(row.status, "running");
        assert!(row.decided_at.is_some());
    }

    #[tokio::test]
    async fn reject_after_claim_is_false_and_finish_after_reject_changes_nothing() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        let claimed = add_approval(&pool, "k", "{}", "s1", now).await.unwrap();
        let rejected = add_approval(&pool, "k", "{}", "s2", now).await.unwrap();

        assert!(claim_approval(&pool, claimed, now).await.unwrap());
        assert!(!reject_approval(&pool, claimed, now).await.unwrap());
        assert_eq!(
            get_approval(&pool, claimed).await.unwrap().unwrap().status,
            "running"
        );

        assert!(reject_approval(&pool, rejected, now).await.unwrap());
        finish_approval(&pool, rejected, true, "should not apply")
            .await
            .unwrap();
        let row = get_approval(&pool, rejected).await.unwrap().unwrap();
        assert_eq!(row.status, "rejected");
        assert_eq!(row.result, None);
    }

    #[tokio::test]
    async fn fail_running_only_fails_running_approvals() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        let pending = add_approval(&pool, "k", "{}", "pending", now)
            .await
            .unwrap();
        let running = add_approval(&pool, "k", "{}", "running", now)
            .await
            .unwrap();
        let done = add_approval(&pool, "k", "{}", "done", now).await.unwrap();
        let rejected = add_approval(&pool, "k", "{}", "rejected", now)
            .await
            .unwrap();

        assert!(claim_approval(&pool, running, now).await.unwrap());
        assert!(claim_approval(&pool, done, now).await.unwrap());
        finish_approval(&pool, done, true, "ok").await.unwrap();
        assert!(reject_approval(&pool, rejected, now).await.unwrap());

        let listed = list_approvals(&pool, 10).await.unwrap();
        assert_eq!(listed[0].id, pending);

        fail_running(&pool, "app restarted").await.unwrap();
        assert_eq!(
            get_approval(&pool, pending).await.unwrap().unwrap().status,
            "pending"
        );
        let running_row = get_approval(&pool, running).await.unwrap().unwrap();
        assert_eq!(running_row.status, "failed");
        assert_eq!(running_row.result.as_deref(), Some("app restarted"));
        let done_row = get_approval(&pool, done).await.unwrap().unwrap();
        assert_eq!(done_row.status, "done");
        assert_eq!(done_row.result.as_deref(), Some("ok"));
        assert_eq!(
            get_approval(&pool, rejected).await.unwrap().unwrap().status,
            "rejected"
        );
    }

    #[tokio::test]
    async fn briefs_upsert_and_return_latest() {
        let (_d, pool) = pool().await;
        assert_eq!(latest_brief(&pool).await.unwrap(), None);
        save_brief(&pool, "2026-12-29", "old", false, "2026-12-29T09:00:00Z")
            .await
            .unwrap();
        save_brief(&pool, "2026-12-30", "v1", false, "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        save_brief(&pool, "2026-12-30", "v2", true, "2026-12-30T09:05:00Z")
            .await
            .unwrap();

        let latest = latest_brief(&pool).await.unwrap().unwrap();
        assert_eq!(latest.day, "2026-12-30");
        assert_eq!(latest.content, "v2");
        assert!(latest.by_model);
    }

    #[tokio::test]
    async fn wipe_empties_all_seven_tables() {
        let (_d, pool) = pool().await;
        let now = "2026-12-30T09:00:00Z";
        save_triage(&pool, &[triage("k1", "v1", "today")])
            .await
            .unwrap();
        save_label(&pool, "k1", "v1", true, now).await.unwrap();
        add_reminder(&pool, "rem", now, now).await.unwrap();
        add_memory(&pool, "mem", now).await.unwrap();
        add_message(&pool, 1, "user", "hi", now).await.unwrap();
        add_approval(&pool, "kind", "{}", "sum", now).await.unwrap();
        save_brief(&pool, "2026-12-30", "brief", true, now)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO assistant_projects (name, path, created_at)
             VALUES ('astryn', '/work/astryn', ?1)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO assistant_sessions (project_id, project_name, tool, prompt, status, started_at)
             VALUES (1, 'astryn', 'claude', 'fix bug', 'done', ?1)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        wipe(&pool).await.unwrap();

        for table in TABLES {
            let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(n, 0, "{table} not emptied");
        }
    }
}
