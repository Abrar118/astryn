//! Files a job made. Each is recorded, so it can be undone and so that a file
//! the owner changed afterwards is never rebuilt over.

use std::path::Path;

use sqlx::SqlitePool;

use super::{folder, store};

/// True when writing `rel` would lose nothing: it doesn't exist, or it is just
/// as Astryn last made it.
pub async fn replaceable(
    pool: &SqlitePool,
    folder_id: i64,
    root: &Path,
    rel: &str,
) -> Result<bool, String> {
    let on_disk = folder::result_fingerprint(root, rel)?;
    match on_disk {
        None => Ok(true),
        Some(on_disk) => Ok(store::made_fingerprint(pool, folder_id, rel).await? == Some(on_disk)),
    }
}

/// Writes a made file and records how to undo it.
pub async fn write(
    pool: &SqlitePool,
    folder_id: i64,
    root: &Path,
    rel: &str,
    bytes: &[u8],
    script: Option<&str>,
    now: &str,
) -> Result<(), String> {
    let before = match folder::result_fingerprint(root, rel)? {
        Some(_) => Some(folder::read_bytes(root, rel)?),
        None => None,
    };
    let fingerprint = folder::write_result(root, rel, bytes)?;
    let recorded = store::add_result(
        pool,
        folder_id,
        rel,
        before.as_deref(),
        &fingerprint,
        script,
        now,
    )
    .await;
    if let Err(err) = recorded {
        let _ = match &before {
            Some(old) => folder::write_result(root, rel, old).map(|_| ()),
            None => folder::remove_result(root, rel, &fingerprint),
        };
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_state;
    use crate::files::edits;
    use std::fs;

    const NOW: &str = "2027-01-02T10:00:00Z";

    #[tokio::test]
    async fn a_made_file_is_undone_and_never_rebuilt_over_other_changes() {
        let (_db, state) = test_state(&[]).await;
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let folder = store::add_folder(&state.pool, root.to_str().unwrap(), NOW)
            .await
            .unwrap();
        let (pool, id) = (&state.pool, folder.id);
        write(pool, id, &root, "a.pptx", b"one", Some("script"), NOW)
            .await
            .unwrap();
        assert!(replaceable(pool, id, &root, "a.pptx").await.unwrap());
        write(pool, id, &root, "a.pptx", b"two", Some("script 2"), NOW)
            .await
            .unwrap();
        let open = edits::pending(pool, id, "a.pptx").await.unwrap().unwrap();
        assert_eq!((open.count, open.created, open.original), (2, true, None));

        assert!(!edits::undo(pool, id, &root, "a.pptx", false).await.unwrap());
        assert_eq!(fs::read(root.join("a.pptx")).unwrap(), b"one");
        assert!(replaceable(pool, id, &root, "a.pptx").await.unwrap());

        // Edited in another program: neither rebuilt over nor undone.
        fs::write(root.join("a.pptx"), b"mine").unwrap();
        assert!(!replaceable(pool, id, &root, "a.pptx").await.unwrap());
        assert!(edits::undo(pool, id, &root, "a.pptx", true).await.is_err());
        fs::write(root.join("a.pptx"), b"one").unwrap();
        assert!(edits::undo(pool, id, &root, "a.pptx", true).await.unwrap());
        assert!(!root.join("a.pptx").exists());
    }
}
