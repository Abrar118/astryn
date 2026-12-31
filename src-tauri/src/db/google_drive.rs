//! Google Drive export stamps: which revision of each Drive file is cached in
//! `docs_files`, and where it opens in the browser.

use std::collections::HashMap;

use sqlx::SqlitePool;

/// One exported Drive file.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct DriveStamp {
    pub file_id: String,
    pub path: String,
    pub modified_time: String,
    pub version: String,
    pub web_view_link: Option<String>,
}

/// A source's stamps keyed by Drive file id.
pub async fn load_stamps(
    pool: &SqlitePool,
    source_id: &str,
) -> Result<HashMap<String, DriveStamp>, sqlx::Error> {
    let rows: Vec<DriveStamp> = sqlx::query_as(
        "SELECT file_id, path, modified_time, version, web_view_link
         FROM google_drive_files WHERE source_id = ?1",
    )
    .bind(source_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|s| (s.file_id.clone(), s)).collect())
}

/// Replace a source's stamps with `stamps`. Nothing is written for a source that
/// was removed meanwhile (so no orphan rows outlive `remove_docs_source`).
pub async fn replace_stamps(
    pool: &SqlitePool,
    source_id: &str,
    stamps: &[DriveStamp],
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM google_drive_files WHERE source_id = ?1")
        .bind(source_id)
        .execute(&mut *tx)
        .await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs_sources WHERE id = ?1)")
            .bind(source_id)
            .fetch_one(&mut *tx)
            .await?;
    if exists {
        for s in stamps {
            sqlx::query(
                "INSERT INTO google_drive_files
                   (source_id, file_id, path, modified_time, version, web_view_link)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(source_id)
            .bind(&s.file_id)
            .bind(&s.path)
            .bind(&s.modified_time)
            .bind(&s.version)
            .bind(&s.web_view_link)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await
}

/// Where a cached document opens in Google (`None` for a folder or unknown path),
/// carrying `authuser=<email>` for the Drive source's owning account.
pub async fn load_web_link(
    pool: &SqlitePool,
    source_id: &str,
    path: &str,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT f.web_view_link, NULLIF(a.email, '')
         FROM google_drive_files f
         LEFT JOIN docs_sources s ON s.id = f.source_id
         LEFT JOIN google_accounts a ON a.id = s.google_account_id
         WHERE f.source_id = ?1 AND f.path = ?2",
    )
    .bind(source_id)
    .bind(path)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .and_then(|(link, email)| link.map(|u| crate::google::with_authuser(&u, email.as_deref()))))
}
