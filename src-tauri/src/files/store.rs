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
        "DELETE FROM file_folders",
    ] {
        sqlx::query(sql).execute(pool).await?;
    }
    Ok(())
}
