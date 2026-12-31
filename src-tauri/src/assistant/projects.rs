//! Allowlisted Git repository folders the local assistant may open.

use std::path::{Path, PathBuf};

use serde::Serialize;
use sqlx::SqlitePool;

use crate::local_docs;

pub const MAX_PROJECTS: i64 = 20;

const NOT_ABS_MSG: &str = "Project path must be an absolute path.";
const MISSING_MSG: &str = "That folder doesn't exist or can't be read.";
const NOT_DIR_MSG: &str = "Project path must be a folder.";
const LINK_MSG: &str = "Project folder can't be a symlink or junction.";
const NOT_GIT_MSG: &str = "That folder isn't a Git repository (missing .git).";
const ROOT_MSG: &str = "A drive root can't be added as a project.";
const HOME_MSG: &str = "Your home folder can't be added as a project.";
const LIMIT_MSG: &str = "You can add at most 20 projects.";
const DUPLICATE_MSG: &str = "That project is already added.";
const INVALID_PATH_MSG: &str = "Project path isn't valid UTF-8.";

/// Full row returned to Settings in the desktop UI. Never returned to the model.
#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRow {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub created_at: String,
}

/// Minimal shape exposed to the model via `list_projects` (never contains a path).
#[derive(Debug, Clone, Serialize, sqlx::FromRow, PartialEq, Eq)]
pub struct ProjectRef {
    pub id: i64,
    pub name: String,
}

#[cfg(windows)]
pub(crate) fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(crate) fn is_reparse_point(_meta: &std::fs::Metadata) -> bool {
    false
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(p) = std::env::var_os("USERPROFILE").filter(|s| !s.is_empty()) {
            return Some(PathBuf::from(p));
        }
        let drive = std::env::var_os("HOMEDRIVE").filter(|s| !s.is_empty())?;
        let path = std::env::var_os("HOMEPATH").filter(|s| !s.is_empty())?;
        let mut buf = PathBuf::from(drive);
        buf.push(path);
        Some(buf)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }
}

fn check_with_home(path: &Path, home: Option<&Path>) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(NOT_ABS_MSG.to_string());
    }
    if path.parent().is_none() {
        return Err(ROOT_MSG.to_string());
    }

    let meta = std::fs::symlink_metadata(path).map_err(|_| MISSING_MSG.to_string())?;
    if meta.file_type().is_symlink() || is_reparse_point(&meta) {
        return Err(LINK_MSG.to_string());
    }
    if !meta.is_dir() {
        return Err(NOT_DIR_MSG.to_string());
    }

    let canonical_raw = std::fs::canonicalize(path).map_err(|_| MISSING_MSG.to_string())?;
    let canonical_str =
        local_docs::plain_path(&canonical_raw).ok_or_else(|| INVALID_PATH_MSG.to_string())?;
    let canonical = PathBuf::from(&canonical_str);
    if !canonical.is_dir() {
        return Err(NOT_DIR_MSG.to_string());
    }
    if canonical.parent().is_none() {
        return Err(ROOT_MSG.to_string());
    }
    if canonical != path {
        return Err(LINK_MSG.to_string());
    }

    if let Some(home) = home {
        let home_canon = std::fs::canonicalize(home)
            .ok()
            .and_then(|p| local_docs::plain_path(&p))
            .map(PathBuf::from);
        if home_canon.as_deref() == Some(canonical.as_path()) || home == canonical.as_path() {
            return Err(HOME_MSG.to_string());
        }
    }

    let git_path = canonical.join(".git");
    let git_meta = std::fs::symlink_metadata(&git_path).map_err(|_| NOT_GIT_MSG.to_string())?;
    if git_meta.file_type().is_symlink() || is_reparse_point(&git_meta) {
        return Err(NOT_GIT_MSG.to_string());
    }
    if !git_meta.is_dir() && !git_meta.is_file() {
        return Err(NOT_GIT_MSG.to_string());
    }

    Ok(canonical)
}

/// Validate a project folder before adding AND on every use.
/// Returns the canonical plain path (without Windows `\\?\` prefix).
pub fn check(path: &Path) -> Result<PathBuf, String> {
    check_with_home(path, home_dir().as_deref())
}

fn project_name(path: &Path) -> String {
    path.file_name()
        .map(|n| {
            n.to_string_lossy()
                .chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .trim()
                .to_string()
        })
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Project".to_string())
}

async fn insert(
    pool: &SqlitePool,
    name: &str,
    path: &str,
    now: &str,
) -> Result<ProjectRow, String> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT id FROM assistant_projects WHERE path = ?1")
            .bind(path)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| "Internal error.".to_string())?;
    if exists.is_some() {
        return Err(DUPLICATE_MSG.to_string());
    }
    let res = sqlx::query(
        "INSERT INTO assistant_projects (name, path, created_at)
         SELECT ?1, ?2, ?3
         WHERE (SELECT COUNT(*) FROM assistant_projects) < ?4",
    )
    .bind(name)
    .bind(path)
    .bind(now)
    .bind(MAX_PROJECTS)
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(db_err) = &e {
            if db_err.is_unique_violation() {
                return DUPLICATE_MSG.to_string();
            }
        }
        "Internal error.".to_string()
    })?;
    if res.rows_affected() != 1 {
        return Err(LIMIT_MSG.to_string());
    }
    let id = res.last_insert_rowid();
    tx.commit()
        .await
        .map_err(|_| "Internal error.".to_string())?;
    Ok(ProjectRow {
        id,
        name: name.to_string(),
        path: path.to_string(),
        created_at: now.to_string(),
    })
}

pub async fn add(pool: &SqlitePool, path: &str, now: &str) -> Result<ProjectRow, String> {
    let raw = path.to_string();
    let checked = tokio::task::spawn_blocking(move || check(Path::new(&raw)))
        .await
        .map_err(|_| "Internal error.".to_string())??;
    let stored_path =
        local_docs::plain_path(&checked).ok_or_else(|| INVALID_PATH_MSG.to_string())?;
    let name = project_name(&checked);
    insert(pool, &name, &stored_path, now).await
}

pub async fn list(pool: &SqlitePool) -> Result<Vec<ProjectRow>, sqlx::Error> {
    sqlx::query_as::<_, ProjectRow>(
        "SELECT id, name, path, created_at
         FROM assistant_projects
         ORDER BY name ASC, id ASC",
    )
    .fetch_all(pool)
    .await
}

/// Lists only `id` and `name` for the assistant tool; never selects `path`.
pub async fn list_refs(pool: &SqlitePool) -> Result<Vec<ProjectRef>, sqlx::Error> {
    sqlx::query_as::<_, ProjectRef>(
        "SELECT id, name
         FROM assistant_projects
         ORDER BY name ASC, id ASC",
    )
    .fetch_all(pool)
    .await
}

pub async fn remove(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    let res = sqlx::query("DELETE FROM assistant_projects WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn canon_plain(p: &Path) -> PathBuf {
        let c = fs::canonicalize(p).unwrap();
        PathBuf::from(local_docs::plain_path(&c).unwrap())
    }

    fn make_git_repo(parent: &Path, name: &str, git_as_file: bool) -> PathBuf {
        let repo = parent.join(name);
        fs::create_dir_all(&repo).unwrap();
        if git_as_file {
            fs::write(repo.join(".git"), "gitdir: /some/worktree").unwrap();
        } else {
            fs::create_dir(repo.join(".git")).unwrap();
        }
        canon_plain(&repo)
    }

    #[cfg(windows)]
    fn make_dir_link(link: &Path, target: &Path) {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .expect("run mklink /J");
        assert!(status.success(), "mklink /J failed");
    }

    #[cfg(unix)]
    fn make_dir_link(link: &Path, target: &Path) {
        std::os::unix::fs::symlink(target, link).expect("create symlink");
    }

    #[test]
    fn check_accepts_git_dir_and_git_file_and_refuses_every_bad_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = canon_plain(dir.path());

        let repo_dir = make_git_repo(&root, "repo-dir", false);
        let repo_file = make_git_repo(&root, "repo-file", true);
        let plain_dir = root.join("not-a-repo");
        fs::create_dir(&plain_dir).unwrap();
        let regular_file = root.join("file.txt");
        fs::write(&regular_file, "hello").unwrap();

        let fake_home = make_git_repo(&root, "home", false);
        let repo_in_home = make_git_repo(&fake_home, "nested", false);

        assert_eq!(
            check_with_home(&repo_dir, Some(&fake_home)).unwrap(),
            repo_dir
        );
        assert_eq!(
            check_with_home(&repo_file, Some(&fake_home)).unwrap(),
            repo_file
        );
        // A repository inside the home folder is allowed; only the home folder itself is refused.
        assert_eq!(
            check_with_home(&repo_in_home, Some(&fake_home)).unwrap(),
            repo_in_home
        );

        assert_eq!(
            check_with_home(Path::new(""), Some(&fake_home)).unwrap_err(),
            NOT_ABS_MSG
        );
        assert_eq!(
            check_with_home(Path::new("relative/repo"), Some(&fake_home)).unwrap_err(),
            NOT_ABS_MSG
        );
        assert_eq!(
            check_with_home(&root.join("missing"), Some(&fake_home)).unwrap_err(),
            MISSING_MSG
        );
        assert_eq!(
            check_with_home(&regular_file, Some(&fake_home)).unwrap_err(),
            NOT_DIR_MSG
        );
        assert_eq!(
            check_with_home(&plain_dir, Some(&fake_home)).unwrap_err(),
            NOT_GIT_MSG
        );

        let drive_root = root.ancestors().last().unwrap();
        assert_eq!(
            check_with_home(drive_root, Some(&fake_home)).unwrap_err(),
            ROOT_MSG
        );
        assert_eq!(
            check_with_home(&fake_home, Some(&fake_home)).unwrap_err(),
            HOME_MSG
        );

        let dotdot = root.join("not-a-repo").join("..").join("repo-dir");
        assert_eq!(
            check_with_home(&dotdot, Some(&fake_home)).unwrap_err(),
            LINK_MSG
        );
    }

    #[tokio::test]
    async fn link_is_refused_when_adding_and_after_replacing_an_added_folder() {
        let (_d, pool) = pool().await;
        let dir = tempfile::tempdir().unwrap();
        let root = canon_plain(dir.path());

        let target = make_git_repo(&root, "target", false);
        let direct_link = root.join("direct-link");
        make_dir_link(&direct_link, &target);

        let err = add(&pool, direct_link.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap_err();
        assert_eq!(err, LINK_MSG);
        let _ = fs::remove_dir(&direct_link);

        // Add a real folder, then replace it at the same path with a symlink/junction.
        let real = make_git_repo(&root, "real", false);
        let saved = add(&pool, real.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();
        assert_eq!(saved.name, "real");

        fs::remove_dir_all(&real).unwrap();
        make_dir_link(&real, &target);

        let recheck_err = check(Path::new(&saved.path)).unwrap_err();
        assert_eq!(recheck_err, LINK_MSG);
        let _ = fs::remove_dir(&real);
    }

    #[cfg(unix)]
    #[test]
    fn check_refuses_symlink_git_entry() {
        let dir = tempfile::tempdir().unwrap();
        let root = canon_plain(dir.path());
        let other = root.join("other-git");
        fs::create_dir(&other).unwrap();
        let repo = root.join("repo");
        fs::create_dir(&repo).unwrap();
        std::os::unix::fs::symlink(&other, repo.join(".git")).unwrap();

        assert_eq!(check_with_home(&repo, None).unwrap_err(), NOT_GIT_MSG);
    }

    #[tokio::test]
    async fn enforces_duplicates_twenty_cap_and_removes_rows() {
        let (_d, pool) = pool().await;
        let dir = tempfile::tempdir().unwrap();
        let root = canon_plain(dir.path());
        let now = "2026-12-30T09:00:00Z";

        let mut repos = Vec::new();
        for i in 0..21 {
            repos.push(make_git_repo(&root, &format!("p{i:02}"), false));
        }

        let mut ids = Vec::new();
        for repo in &repos[..20] {
            let row = add(&pool, repo.to_str().unwrap(), now).await.unwrap();
            ids.push(row.id);
        }

        // Duplicate is refused with duplicate error even at cap.
        let dup_err = add(&pool, repos[0].to_str().unwrap(), now)
            .await
            .unwrap_err();
        assert_eq!(dup_err, DUPLICATE_MSG);

        // 21st distinct project is refused.
        let cap_err = add(&pool, repos[20].to_str().unwrap(), now)
            .await
            .unwrap_err();
        assert_eq!(cap_err, LIMIT_MSG);

        assert_eq!(list(&pool).await.unwrap().len(), 20);
        let refs = list_refs(&pool).await.unwrap();
        assert_eq!(refs.len(), 20);
        let json = serde_json::to_value(&refs).unwrap();
        for item in json.as_array().unwrap() {
            let mut keys: Vec<&str> = item
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort();
            assert_eq!(keys, vec!["id", "name"]);
        }

        assert!(remove(&pool, ids[0]).await.unwrap());
        assert!(!remove(&pool, ids[0]).await.unwrap());
        let added = add(&pool, repos[20].to_str().unwrap(), now).await.unwrap();
        assert_eq!(added.name, "p20");
    }
}
