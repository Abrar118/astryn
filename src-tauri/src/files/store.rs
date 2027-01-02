//! SQLite rows for the Files screen.

use serde::Serialize;
use sqlx::SqlitePool;

pub const MAX_FOLDERS: i64 = 20;
pub const TOO_MANY_MSG: &str = "You can add at most 20 folders.";
const DB_MSG: &str = "Internal error.";

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct FolderRow {
    pub id: i64,
    pub path: String,
    pub added_at: String,
}

fn db(_: sqlx::Error) -> String {
    DB_MSG.to_string()
}

pub async fn folders(pool: &SqlitePool) -> Result<Vec<FolderRow>, String> {
    sqlx::query_as("SELECT id, path, added_at FROM file_folders ORDER BY path")
        .fetch_all(pool)
        .await
        .map_err(db)
}

pub async fn folder(pool: &SqlitePool, id: i64) -> Result<FolderRow, String> {
    sqlx::query_as("SELECT id, path, added_at FROM file_folders WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(db)?
        .ok_or_else(|| "That folder was removed.".to_string())
}

/// Adds a folder, or returns the one already added.
pub async fn add_folder(pool: &SqlitePool, path: &str, now: &str) -> Result<FolderRow, String> {
    sqlx::query(
        "INSERT OR IGNORE INTO file_folders (path, added_at)
         SELECT ?1, ?2 WHERE (SELECT COUNT(*) FROM file_folders) < ?3",
    )
    .bind(path)
    .bind(now)
    .bind(MAX_FOLDERS)
    .execute(pool)
    .await
    .map_err(db)?;
    sqlx::query_as("SELECT id, path, added_at FROM file_folders WHERE path = ?1")
        .bind(path)
        .fetch_optional(pool)
        .await
        .map_err(db)?
        .ok_or_else(|| TOO_MANY_MSG.to_string())
}

/// Forgets a folder with its change history and notes. The files stay.
pub async fn remove_folder(pool: &SqlitePool, id: i64) -> Result<(), String> {
    let mut tx = pool.begin().await.map_err(db)?;
    for sql in [
        "DELETE FROM file_edits WHERE folder_id = ?1",
        "DELETE FROM file_notes WHERE folder_id = ?1",
        "DELETE FROM file_builds WHERE folder_id = ?1",
        "DELETE FROM file_folders WHERE id = ?1",
    ] {
        sqlx::query(sql)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
    }
    tx.commit().await.map_err(db)
}

pub async fn wipe(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    for sql in [
        "DELETE FROM file_edits",
        "DELETE FROM file_notes",
        "DELETE FROM file_builds",
        "DELETE FROM file_folders",
    ] {
        sqlx::query(sql).execute(pool).await?;
    }
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EditRow {
    pub id: i64,
    /// `None` when the change created the file.
    pub before: Option<String>,
    pub after: String,
    /// A made file's bytes from before; `after_fingerprint` is then set.
    pub before_bytes: Option<Vec<u8>>,
    pub after_fingerprint: Option<String>,
}

pub async fn add_edit(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
    before: Option<&str>,
    after: &str,
    now: &str,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO file_edits (folder_id, path, before, after, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(folder_id)
    .bind(path)
    .bind(before)
    .bind(after)
    .bind(now)
    .execute(pool)
    .await
    .map_err(db)?;
    Ok(())
}

/// Changes neither accepted nor undone, oldest first.
pub async fn open_edits(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
) -> Result<Vec<EditRow>, String> {
    sqlx::query_as(
        "SELECT id, before, after, before_bytes, after_fingerprint FROM file_edits
         WHERE folder_id = ?1 AND path = ?2 AND status = 'open' ORDER BY id",
    )
    .bind(folder_id)
    .bind(path)
    .fetch_all(pool)
    .await
    .map_err(db)
}

/// Closes changes and drops their text, which is no longer needed.
pub async fn set_edit_status(pool: &SqlitePool, ids: &[i64], status: &str) -> Result<(), String> {
    for id in ids {
        sqlx::query(
            "UPDATE file_edits SET status = ?2, before = NULL, before_bytes = NULL, after = ''
             WHERE id = ?1",
        )
        .bind(id)
        .bind(status)
        .execute(pool)
        .await
        .map_err(db)?;
    }
    Ok(())
}

pub const MAX_QUOTE_CHARS: usize = 2_000;
pub const MAX_COMMENT_CHARS: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct NoteRow {
    pub id: i64,
    pub page: Option<i64>,
    pub quote: String,
    pub comment: String,
    pub status: String,
}

pub async fn notes(pool: &SqlitePool, folder_id: i64, path: &str) -> Result<Vec<NoteRow>, String> {
    sqlx::query_as(
        "SELECT id, page, quote, comment, status FROM file_notes
         WHERE folder_id = ?1 AND path = ?2 ORDER BY id",
    )
    .bind(folder_id)
    .bind(path)
    .fetch_all(pool)
    .await
    .map_err(db)
}

pub async fn add_note(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
    page: Option<i64>,
    quote: &str,
    comment: &str,
    now: &str,
) -> Result<(), String> {
    let (quote, comment) = (quote.trim(), comment.trim());
    if quote.is_empty() || comment.is_empty() {
        return Err("A note needs highlighted text and a comment.".to_string());
    }
    let quote: String = quote.chars().take(MAX_QUOTE_CHARS).collect();
    if comment.chars().count() > MAX_COMMENT_CHARS {
        return Err("A note can be at most 1,000 characters.".to_string());
    }
    sqlx::query(
        "INSERT INTO file_notes (folder_id, path, page, quote, comment, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(folder_id)
    .bind(path)
    .bind(page)
    .bind(quote)
    .bind(comment)
    .bind(now)
    .execute(pool)
    .await
    .map_err(db)?;
    Ok(())
}

pub async fn set_note_done(pool: &SqlitePool, id: i64, done: bool) -> Result<(), String> {
    sqlx::query("UPDATE file_notes SET status = ?2 WHERE id = ?1")
        .bind(id)
        .bind(if done { "done" } else { "open" })
        .execute(pool)
        .await
        .map_err(db)?;
    Ok(())
}

pub async fn delete_note(pool: &SqlitePool, id: i64) -> Result<(), String> {
    sqlx::query("DELETE FROM file_notes WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await
        .map_err(db)?;
    Ok(())
}

/// The fingerprint of the file Astryn last built or made at `path`.
pub async fn made_fingerprint(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
) -> Result<Option<String>, String> {
    sqlx::query_scalar("SELECT fingerprint FROM file_builds WHERE folder_id = ?1 AND path = ?2")
        .bind(folder_id)
        .bind(path)
        .fetch_optional(pool)
        .await
        .map_err(db)
}

pub async fn set_made(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
    fingerprint: &str,
    script: Option<&str>,
) -> Result<(), String> {
    sqlx::query(
        "INSERT OR REPLACE INTO file_builds (folder_id, path, fingerprint, script)
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(folder_id)
    .bind(path)
    .bind(fingerprint)
    .bind(script)
    .execute(pool)
    .await
    .map_err(db)?;
    Ok(())
}

/// The script behind a slide deck Astryn made.
pub async fn script(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
) -> Result<Option<String>, String> {
    let row: Option<Option<String>> =
        sqlx::query_scalar("SELECT script FROM file_builds WHERE folder_id = ?1 AND path = ?2")
            .bind(folder_id)
            .bind(path)
            .fetch_optional(pool)
            .await
            .map_err(db)?;
    Ok(row.flatten())
}

/// Records a made file, with the bytes it replaced so that it can be undone.
pub async fn add_result(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
    before: Option<&[u8]>,
    fingerprint: &str,
    script: Option<&str>,
    now: &str,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO file_edits
             (folder_id, path, after, before_bytes, after_fingerprint, created_at)
         VALUES (?1, ?2, '', ?3, ?4, ?5)",
    )
    .bind(folder_id)
    .bind(path)
    .bind(before)
    .bind(fingerprint)
    .bind(now)
    .execute(pool)
    .await
    .map_err(db)?;
    set_made(pool, folder_id, path, fingerprint, script).await
}

/// After an undo: the restored file counts as Astryn's only if Astryn made that
/// exact version.
pub async fn restore_made(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
    restored: Option<&str>,
) -> Result<(), String> {
    let ours: bool = match restored {
        Some(fingerprint) => sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM file_edits
             WHERE folder_id = ?1 AND path = ?2 AND after_fingerprint = ?3)",
        )
        .bind(folder_id)
        .bind(path)
        .bind(fingerprint)
        .fetch_one(pool)
        .await
        .map_err(db)?,
        None => false,
    };
    let sql = if ours {
        "UPDATE file_builds SET fingerprint = ?3 WHERE folder_id = ?1 AND path = ?2"
    } else {
        "DELETE FROM file_builds WHERE folder_id = ?1 AND path = ?2 AND ?3 IS ?3"
    };
    sqlx::query(sql)
        .bind(folder_id)
        .bind(path)
        .bind(restored)
        .execute(pool)
        .await
        .map_err(db)?;
    Ok(())
}
