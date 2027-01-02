//! The assistant's changes to files. Each one is written at once and recorded,
//! so the owner can look at it and undo it.

use std::path::Path;

use serde::Serialize;
use sqlx::SqlitePool;

use super::{folder, store};

pub const STALE_MSG: &str = "The file changed since you read it. Call read_file again.";
pub const MISSING_MSG: &str =
    "That old text is not in the file. Call read_file again and copy it exactly.";
pub const REPEATED_MSG: &str =
    "That old text appears more than once. Include more lines around it.";
pub const NOTHING_MSG: &str = "The old and new text are the same.";
pub const CHANGED_SINCE_MSG: &str =
    "This file changed since that edit, so undo would lose your changes. The marks show what differs.";
const NO_EDIT_MSG: &str = "There is nothing to undo.";

/// The part of a fingerprint the model is asked to copy back.
pub fn short(fingerprint: &str) -> &str {
    fingerprint.get(..16).unwrap_or(fingerprint)
}

/// Replaces `old`, which must appear exactly once in the version the model read.
/// Returns the new fingerprint.
#[allow(clippy::too_many_arguments)]
pub async fn edit(
    pool: &SqlitePool,
    folder_id: i64,
    root: &Path,
    path: &str,
    fingerprint: &str,
    old: &str,
    new: &str,
    now: &str,
) -> Result<String, String> {
    let file = folder::read_text(root, path)?;
    if let Some(reason) = file.read_only {
        return Err(reason);
    }
    if fingerprint.len() < 16 || !file.fingerprint.starts_with(fingerprint) {
        return Err(STALE_MSG.to_string());
    }
    let old = old.replace("\r\n", "\n");
    let new = new.replace("\r\n", "\n");
    if old == new {
        return Err(NOTHING_MSG.to_string());
    }
    let at = file.content.find(&old).filter(|_| !old.is_empty());
    let Some(at) = at else {
        return Err(MISSING_MSG.to_string());
    };
    // Searched from the next character, so overlapping repeats count too.
    let next = at + old.chars().next().map_or(1, char::len_utf8);
    if file.content[next..].contains(&old) {
        return Err(REPEATED_MSG.to_string());
    }
    let mut after = file.content.clone();
    after.replace_range(at..at + old.len(), &new);
    let saved = folder::save_text(root, path, &after, &file.fingerprint)?;
    let recorded = store::add_edit(pool, folder_id, path, Some(&file.content), &after, now).await;
    if let Err(err) = recorded {
        // A change that can't be undone must not stay.
        let _ = folder::save_text(root, path, &file.content, &saved);
        return Err(err);
    }
    Ok(saved)
}

/// Makes a new file. Returns its fingerprint.
pub async fn create(
    pool: &SqlitePool,
    folder_id: i64,
    root: &Path,
    path: &str,
    content: &str,
    now: &str,
) -> Result<String, String> {
    let content = content.replace("\r\n", "\n");
    let saved = folder::create_text(root, path, &content)?;
    if let Err(err) = store::add_edit(pool, folder_id, path, None, &content, now).await {
        let _ = folder::remove_unchanged(root, path, &saved);
        return Err(err);
    }
    Ok(saved)
}

/// What the owner has not yet accepted or undone in one file.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    /// The text before the first of these changes, empty for a new file; `None`
    /// for a file a job made, which has no marks to show.
    pub original: Option<String>,
    pub count: usize,
    pub created: bool,
}

pub async fn pending(
    pool: &SqlitePool,
    folder_id: i64,
    path: &str,
) -> Result<Option<Pending>, String> {
    let edits = store::open_edits(pool, folder_id, path).await?;
    Ok(edits.first().map(|first| {
        let made = edits.iter().any(|e| e.after_fingerprint.is_some());
        Pending {
            original: (!made).then(|| first.before.clone().unwrap_or_default()),
            count: edits.len(),
            created: first.before.is_none() && first.before_bytes.is_none(),
        }
    }))
}

pub async fn accept(pool: &SqlitePool, folder_id: i64, path: &str) -> Result<(), String> {
    let ids: Vec<i64> = store::open_edits(pool, folder_id, path)
        .await?
        .iter()
        .map(|e| e.id)
        .collect();
    store::set_edit_status(pool, &ids, "accepted").await
}

/// Puts back the text from before the last change, or before all of them. Stops
/// at a change made in between by someone else, and never overwrites one.
/// Returns true when undoing removed the file.
pub async fn undo(
    pool: &SqlitePool,
    folder_id: i64,
    root: &Path,
    path: &str,
    all: bool,
) -> Result<bool, String> {
    let edits = store::open_edits(pool, folder_id, path).await?;
    let last = edits.last().ok_or_else(|| NO_EDIT_MSG.to_string())?;
    if last.after_fingerprint.is_some() {
        return undo_made(pool, folder_id, root, path, &edits, all).await;
    }
    let file = folder::read_text(root, path)?;
    if file.content != last.after {
        return Err(CHANGED_SINCE_MSG.to_string());
    }
    let mut first = edits.len() - 1;
    while all
        && first > 0
        && edits[first - 1].after_fingerprint.is_none()
        && edits[first].before.as_deref() == Some(edits[first - 1].after.as_str())
    {
        first -= 1;
    }
    let removed = match &edits[first].before {
        Some(before) => {
            folder::save_text(root, path, before, &file.fingerprint)?;
            false
        }
        None => {
            folder::remove_unchanged(root, path, &file.fingerprint)?;
            true
        }
    };
    let ids: Vec<i64> = edits[first..].iter().map(|e| e.id).collect();
    store::set_edit_status(pool, &ids, "undone").await?;
    Ok(removed)
}

/// `undo` for files a job made, which are compared by fingerprint.
async fn undo_made(
    pool: &SqlitePool,
    folder_id: i64,
    root: &Path,
    path: &str,
    edits: &[store::EditRow],
    all: bool,
) -> Result<bool, String> {
    let mut first = edits.len() - 1;
    let on_disk = folder::result_fingerprint(root, path)?;
    let Some(on_disk) = on_disk.filter(|f| Some(f) == edits[first].after_fingerprint.as_ref())
    else {
        return Err(CHANGED_SINCE_MSG.to_string());
    };
    while all
        && first > 0
        && edits[first - 1].after_fingerprint.is_some()
        && edits[first - 1].after_fingerprint
            == edits[first]
                .before_bytes
                .as_deref()
                .map(folder::fingerprint)
    {
        first -= 1;
    }
    let restored = match &edits[first].before_bytes {
        Some(before) => Some(folder::write_result(root, path, before)?),
        None => {
            folder::remove_result(root, path, &on_disk)?;
            None
        }
    };
    store::restore_made(pool, folder_id, path, restored.as_deref()).await?;
    let ids: Vec<i64> = edits[first..].iter().map(|e| e.id).collect();
    store::set_edit_status(pool, &ids, "undone").await?;
    Ok(restored.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_state;
    use std::fs;

    const NOW: &str = "2027-01-02T10:00:00Z";

    /// The folder, the database, the folder id, and the database's own folder.
    async fn setup(content: &str) -> (tempfile::TempDir, SqlitePool, i64, tempfile::TempDir) {
        let (db, state) = test_state(&[]).await;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.md"), content).unwrap();
        let row = store::add_folder(&state.pool, dir.path().to_str().unwrap(), NOW)
            .await
            .unwrap();
        (dir, state.pool, row.id, db)
    }

    fn read(dir: &tempfile::TempDir) -> String {
        fs::read_to_string(dir.path().join("a.md")).unwrap()
    }

    fn seen(dir: &tempfile::TempDir) -> String {
        short(&folder::read_text(dir.path(), "a.md").unwrap().fingerprint).to_string()
    }

    async fn change(
        pool: &SqlitePool,
        id: i64,
        dir: &tempfile::TempDir,
        old: &str,
        new: &str,
    ) -> Result<String, String> {
        edit(pool, id, dir.path(), "a.md", &seen(dir), old, new, NOW).await
    }

    #[tokio::test]
    async fn a_wrong_fingerprint_or_unclear_old_text_writes_nothing() {
        let (dir, pool, id, _db) = setup("one two two ééé\n").await;
        let stale = edit(
            &pool,
            id,
            dir.path(),
            "a.md",
            "0000000000000000",
            "one",
            "1",
            NOW,
        )
        .await;
        assert_eq!(stale.unwrap_err(), STALE_MSG);
        let empty = edit(&pool, id, dir.path(), "a.md", "", "one", "1", NOW).await;
        assert_eq!(empty.unwrap_err(), STALE_MSG);
        for (old, why) in [
            ("three", MISSING_MSG),
            ("", MISSING_MSG),
            ("two", REPEATED_MSG),
            ("éé", REPEATED_MSG),
        ] {
            let err = change(&pool, id, &dir, old, "x").await.unwrap_err();
            assert_eq!(err, why, "{old}");
        }
        assert_eq!(read(&dir), "one two two ééé\n");
        assert_eq!(pending(&pool, id, "a.md").await.unwrap(), None);
    }

    #[tokio::test]
    async fn edits_can_be_undone_one_at_a_time_or_all_at_once() {
        let (dir, pool, id, _db) = setup("alpha\r\nbeta\r\n").await;
        change(&pool, id, &dir, "alpha", "first").await.unwrap();
        change(&pool, id, &dir, "beta", "second").await.unwrap();
        assert_eq!(read(&dir), "first\r\nsecond\r\n");
        let open = pending(&pool, id, "a.md").await.unwrap().unwrap();
        assert_eq!(open.count, 2);
        assert_eq!(open.original.as_deref(), Some("alpha\nbeta\n"));

        assert!(!undo(&pool, id, dir.path(), "a.md", false).await.unwrap());
        assert_eq!(read(&dir), "first\r\nbeta\r\n");
        change(&pool, id, &dir, "beta", "third").await.unwrap();
        undo(&pool, id, dir.path(), "a.md", true).await.unwrap();
        assert_eq!(read(&dir), "alpha\r\nbeta\r\n");
        assert_eq!(pending(&pool, id, "a.md").await.unwrap(), None);
    }

    #[tokio::test]
    async fn undo_never_overwrites_a_change_made_by_hand() {
        let (dir, pool, id, _db) = setup("alpha\nbeta\n").await;
        change(&pool, id, &dir, "alpha", "first").await.unwrap();
        fs::write(dir.path().join("a.md"), "first\nbeta\nmine\n").unwrap();
        let err = undo(&pool, id, dir.path(), "a.md", true).await.unwrap_err();
        assert_eq!(err, CHANGED_SINCE_MSG);
        assert_eq!(read(&dir), "first\nbeta\nmine\n");
        // A later edit can be undone, but not past the hand-made change.
        change(&pool, id, &dir, "beta", "second").await.unwrap();
        undo(&pool, id, dir.path(), "a.md", true).await.unwrap();
        assert_eq!(read(&dir), "first\nbeta\nmine\n");
        assert_eq!(pending(&pool, id, "a.md").await.unwrap().unwrap().count, 1);
    }

    #[tokio::test]
    async fn undoing_a_new_file_removes_it_and_accept_keeps_the_text() {
        let (dir, pool, id, _db) = setup("x\n").await;
        create(&pool, id, dir.path(), "new.md", "hello\n", NOW)
            .await
            .unwrap();
        assert!(create(&pool, id, dir.path(), "new.md", "again", NOW)
            .await
            .is_err());
        assert!(pending(&pool, id, "new.md").await.unwrap().unwrap().created);
        assert!(undo(&pool, id, dir.path(), "new.md", false).await.unwrap());
        assert!(!dir.path().join("new.md").exists());

        change(&pool, id, &dir, "x", "y").await.unwrap();
        accept(&pool, id, "a.md").await.unwrap();
        assert_eq!(pending(&pool, id, "a.md").await.unwrap(), None);
        assert!(undo(&pool, id, dir.path(), "a.md", true).await.is_err());
        assert_eq!(read(&dir), "y\n");
    }
}
