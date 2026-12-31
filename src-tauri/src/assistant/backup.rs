//! Daily SQLite copy in the owner's `Backups` folder.

use std::path::{Path, PathBuf};

use sqlx::SqlitePool;
use time::format_description::well_known::Iso8601;
use time::{Date, OffsetDateTime};

use super::{approvals, knowledge, projects};
use crate::local_docs;

const KEEP: usize = 7;
const PREFIX: &str = "astryn-";
const SUFFIX: &str = ".db";
const BACKUP_FAILED_MSG: &str = "Couldn't save a database copy.";
const INTERNAL_MSG: &str = "Internal error.";

fn format_name(date: Date) -> String {
    format!(
        "{PREFIX}{:04}-{:02}-{:02}{SUFFIX}",
        date.year(),
        u8::from(date.month()),
        date.day(),
    )
}

fn parse_backup_date(name: &str) -> Option<Date> {
    let mid = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    let bytes = mid.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    Date::parse(mid, &Iso8601::DATE).ok()
}

enum Prepare {
    Skip,
    Write {
        backups: PathBuf,
        part_path: PathBuf,
        part_arg: String,
        final_path: PathBuf,
    },
}

fn prepare(backups: &Path, name: &str) -> Result<Prepare, String> {
    let Ok(meta) = std::fs::symlink_metadata(backups) else {
        return Ok(Prepare::Skip);
    };
    if meta.file_type().is_symlink() || projects::is_reparse_point(&meta) || !meta.is_dir() {
        return Ok(Prepare::Skip);
    }
    if std::fs::read_dir(backups).is_err() {
        return Ok(Prepare::Skip);
    }

    let final_path = backups.join(name);
    match std::fs::symlink_metadata(&final_path) {
        Ok(_) => return Ok(Prepare::Skip),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(BACKUP_FAILED_MSG.to_string()),
    }

    let part_path = backups.join(format!("{name}.part"));
    match std::fs::symlink_metadata(&part_path) {
        Ok(m) if m.file_type().is_symlink() || projects::is_reparse_point(&m) || m.is_dir() => {
            return Err(BACKUP_FAILED_MSG.to_string());
        }
        Ok(_) => {
            std::fs::remove_file(&part_path).map_err(|_| BACKUP_FAILED_MSG.to_string())?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(BACKUP_FAILED_MSG.to_string()),
    }

    let part_arg =
        local_docs::plain_path(&part_path).ok_or_else(|| BACKUP_FAILED_MSG.to_string())?;
    Ok(Prepare::Write {
        backups: backups.to_path_buf(),
        part_path,
        part_arg,
        final_path,
    })
}

fn prune(backups: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(backups) else {
        return;
    };
    let mut copies: Vec<(Date, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(date) = parse_backup_date(name_str) else {
            continue;
        };
        let path = entry.path();
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.file_type().is_symlink() || projects::is_reparse_point(&meta) || !meta.is_file()
            {
                continue;
            }
            copies.push((date, path));
        }
    }
    if copies.len() <= keep {
        return;
    }
    copies.sort_by_key(|(date, _)| *date);
    let remove_count = copies.len() - keep;
    for (_, path) in copies.into_iter().take(remove_count) {
        let _ = std::fs::remove_file(path);
    }
}

pub async fn run(pool: &SqlitePool, now: OffsetDateTime) -> Result<bool, String> {
    let Some(data) = knowledge::data_dir(pool).await? else {
        return Ok(false);
    };
    let date = now.to_offset(approvals::dhaka_offset()).date();
    let name = format_name(date);
    let backups = knowledge::backups_dir(&data);

    let prepared = tokio::task::spawn_blocking(move || prepare(&backups, &name))
        .await
        .map_err(|_| INTERNAL_MSG.to_string())??;

    let Prepare::Write {
        backups,
        part_path,
        part_arg,
        final_path,
    } = prepared
    else {
        return Ok(false);
    };

    let vacuum_res = sqlx::query("VACUUM INTO ?1")
        .bind(&part_arg)
        .execute(pool)
        .await;
    if vacuum_res.is_err() {
        let _ = tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_file(part_path);
        })
        .await;
        return Err(BACKUP_FAILED_MSG.to_string());
    }

    tokio::task::spawn_blocking(move || {
        if std::fs::rename(&part_path, &final_path).is_err() {
            let _ = std::fs::remove_file(&part_path);
            return Err(BACKUP_FAILED_MSG.to_string());
        }
        prune(&backups, KEEP);
        Ok(())
    })
    .await
    .map_err(|_| INTERNAL_MSG.to_string())??;

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use time::macros::{datetime, time};
    use time::Month;

    async fn temp_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/test.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    async fn prepare_data_dir(pool: &SqlitePool) -> (tempfile::TempDir, PathBuf) {
        let data = tempfile::tempdir().unwrap();
        let backups = knowledge::backups_dir(data.path());
        std::fs::create_dir(&backups).unwrap();
        let data_str = local_docs::plain_path(data.path()).unwrap();
        crate::db::save_setting(pool, knowledge::DATA_DIR_KEY, &data_str)
            .await
            .unwrap();
        (data, backups)
    }

    #[tokio::test]
    async fn creates_valid_copy_and_skips_second_run_same_day() {
        let (_db_dir, pool) = temp_pool().await;
        let (_data_dir, backups) = prepare_data_dir(&pool).await;
        crate::db::save_setting(&pool, "backup_marker", "saved-value")
            .await
            .unwrap();

        // Leftover .part for the same day must be replaced cleanly.
        let part = backups.join("astryn-2026-12-30.db.part");
        std::fs::write(&part, b"stale partial").unwrap();

        // 2026-12-30T17:59:00Z is 2026-12-30 23:59:00 in Dhaka (+06:00).
        let first_now = datetime!(2026-12-30 17:59:00 UTC);
        assert!(run(&pool, first_now).await.unwrap());
        assert!(!part.exists());

        let copy_path = backups.join("astryn-2026-12-30.db");
        assert!(copy_path.is_file());

        let opts = SqliteConnectOptions::new()
            .filename(&copy_path)
            .read_only(true);
        let copy_pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
        let saved = crate::db::load_setting(&copy_pool, "backup_marker")
            .await
            .unwrap();
        assert_eq!(saved.as_deref(), Some("saved-value"));
        copy_pool.close().await;

        // Change the live database and run again the same Dhaka day: must do nothing.
        crate::db::save_setting(&pool, "backup_marker", "changed-later")
            .await
            .unwrap();
        assert!(!run(&pool, datetime!(2026-12-30 17:59:59 UTC))
            .await
            .unwrap());

        let opts = SqliteConnectOptions::new()
            .filename(&copy_path)
            .read_only(true);
        let copy_pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
        let saved = crate::db::load_setting(&copy_pool, "backup_marker")
            .await
            .unwrap();
        assert_eq!(saved.as_deref(), Some("saved-value"));
        copy_pool.close().await;

        // 2026-12-30T18:00:00Z is 2026-12-31 00:00:00 in Dhaka (+06:00).
        assert!(run(&pool, datetime!(2026-12-30 18:00:00 UTC))
            .await
            .unwrap());
        assert!(backups.join("astryn-2026-12-31.db").is_file());
    }

    #[tokio::test]
    async fn eighth_copy_removes_only_oldest_and_leaves_unrelated_entries() {
        let (_db_dir, pool) = temp_pool().await;
        let (_data_dir, backups) = prepare_data_dir(&pool).await;

        let notes = backups.join("astryn-notes.db");
        let bad_date = backups.join("astryn-2026-13-40.db");
        let dir_with_date = backups.join("astryn-2026-01-01.db");
        std::fs::write(&notes, b"keep").unwrap();
        std::fs::write(&bad_date, b"keep").unwrap();
        std::fs::create_dir(&dir_with_date).unwrap();

        for day in 2..=9u8 {
            let now = OffsetDateTime::new_utc(
                Date::from_calendar_date(2026, Month::January, day).unwrap(),
                time!(06:00:00),
            );
            assert!(run(&pool, now).await.unwrap(), "day {day}");
        }

        assert!(!backups.join("astryn-2026-01-02.db").exists());
        for day in 3..=9u8 {
            assert!(
                backups
                    .join(format!("astryn-2026-01-{day:02}.db"))
                    .is_file(),
                "day {day} should remain"
            );
        }
        assert!(notes.is_file());
        assert!(bad_date.is_file());
        assert!(dir_with_date.is_dir());
    }

    #[tokio::test]
    async fn missing_data_dir_or_backups_folder_skips_and_creates_nothing() {
        let (_db_dir, pool) = temp_pool().await;
        let now = datetime!(2026-12-30 10:00:00 UTC);

        // No data folder set.
        assert!(!run(&pool, now).await.unwrap());

        // Data folder set, but Backups folder does not exist.
        let data = tempfile::tempdir().unwrap();
        let data_str = local_docs::plain_path(data.path()).unwrap();
        crate::db::save_setting(&pool, knowledge::DATA_DIR_KEY, &data_str)
            .await
            .unwrap();
        let backups = knowledge::backups_dir(data.path());
        assert!(!backups.exists());

        assert!(!run(&pool, now).await.unwrap());
        assert!(!backups.exists());
        assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
    }
}
