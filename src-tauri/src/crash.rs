//! Says at startup that the last run crashed, and where Windows put the crash file.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sqlx::SqlitePool;

use crate::db;

const LAST_STARTED_KEY: &str = "last_started_at";

static NOTE: Mutex<Option<String>> = Mutex::new(None);

/// The newest `<exe>.<pid>.dmp` in `dir` written after `since`.
fn newer_dump(dir: &Path, exe: &str, since: SystemTime) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.starts_with(&format!("{exe}.")) || !name.ends_with(".dmp") {
                return None;
            }
            let written = entry.metadata().ok()?.modified().ok()?;
            (written > since).then(|| (written, entry.path()))
        })
        .max_by_key(|(written, _)| *written)
        .map(|(_, path)| path)
}

/// Compares Windows' crash files with the last start, then records this one.
/// Does nothing where there is no such folder.
pub async fn check(pool: &SqlitePool) {
    let now = SystemTime::now();
    let previous = db::load_setting(pool, LAST_STARTED_KEY)
        .await
        .ok()
        .flatten()
        .and_then(|secs| secs.parse::<u64>().ok());
    let found = previous.and_then(|secs| {
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("CrashDumps");
        let exe = std::env::current_exe()
            .ok()?
            .file_name()?
            .to_str()?
            .to_string();
        newer_dump(&dir, &exe, UNIX_EPOCH + Duration::from_secs(secs))
    });
    *NOTE.lock().unwrap_or_else(|e| e.into_inner()) = found.map(|p| p.display().to_string());
    if let Ok(secs) = now.duration_since(UNIX_EPOCH) {
        let _ = db::save_setting(pool, LAST_STARTED_KEY, &secs.as_secs().to_string()).await;
    }
}

/// The crash file of the last run, once.
#[tauri::command]
pub fn take_crash_note() -> Option<String> {
    NOTE.lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_a_newer_dump_of_this_program() {
        let dir = tempfile::tempdir().unwrap();
        let before = SystemTime::now() - Duration::from_secs(60);
        std::fs::write(dir.path().join("other.exe.1.dmp"), b"x").unwrap();
        assert_eq!(newer_dump(dir.path(), "astryn.exe", before), None);
        std::fs::write(dir.path().join("astryn.exe.2.dmp"), b"x").unwrap();
        assert_eq!(
            newer_dump(dir.path(), "astryn.exe", before),
            Some(dir.path().join("astryn.exe.2.dmp"))
        );
        let after = SystemTime::now() + Duration::from_secs(60);
        assert_eq!(newer_dump(dir.path(), "astryn.exe", after), None);
    }
}
