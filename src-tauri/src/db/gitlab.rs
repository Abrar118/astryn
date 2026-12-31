use std::collections::HashMap;

use sqlx::SqlitePool;

use super::code_host::GITLAB;

/// The GitLab hostname saved in Settings; absent = `gitlab.com`. Not a secret:
/// the personal access token lives in the OS keychain (`gitlab_token`).
pub const GITLAB_HOST_KEY: &str = "gitlab_host";

/// Drop all GitLab cache state (rows, meta, chosen host, favorites). Leaves every
/// other provider alone; callers delete the keychain token.
pub async fn wipe_gitlab_cache(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM gitlab_mrs")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM gitlab_sync_meta")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM settings WHERE key IN (?1, ?2)")
        .bind(GITLAB_HOST_KEY)
        .bind(GITLAB.favorites_key)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Switching host changes whose data the cache holds, so reset it, then store
/// the new host (`None` = `gitlab.com`).
pub async fn switch_host(pool: &SqlitePool, host: Option<&str>) -> Result<(), sqlx::Error> {
    wipe_gitlab_cache(pool).await?;
    if let Some(host) = host {
        crate::db::save_setting(pool, GITLAB_HOST_KEY, host).await?;
    }
    Ok(())
}

pub async fn load_host(pool: &SqlitePool) -> Result<Option<String>, sqlx::Error> {
    crate::db::load_setting(pool, GITLAB_HOST_KEY).await
}

/// The last known pipeline status of each cached MR that has one.
pub async fn pipelines(pool: &SqlitePool) -> Result<HashMap<String, String>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, ci_status FROM gitlab_mrs WHERE ci_status IS NOT NULL AND ci_status <> 'none'",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_host::{parse_project_path, ParsedPr};
    use crate::db::code_host as ch;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn mr(n: i64) -> ParsedPr {
        ParsedPr {
            id: format!("grp/sub/proj#{n}"),
            repo: "grp/sub/proj".into(),
            number: n,
            title: Some("t".into()),
            draft: false,
            mergeable: Some("unknown".into()),
            ci_status: Some("none".into()),
            review_decision: None,
            author_login: Some("me".into()),
            author_avatar: None,
            comment_count: Some(0),
            branch: Some("feature".into()),
            base_branch: Some("main".into()),
            url: Some("u".into()),
            linear_identifier: None,
            updated_at: Some("2026-10-28T00:00:00Z".into()),
            merged_at: None,
            additions: None,
            deletions: None,
            changed_files: None,
            reviewers: Vec::new(),
        }
    }

    #[tokio::test]
    async fn migration_serves_the_shared_cache_with_nested_project_paths() {
        let (_d, pool) = pool().await;
        let repo = parse_project_path("grp/sub/proj").unwrap();
        ch::replace_scope(&pool, GITLAB, "mine", &[mr(1)], "now", false)
            .await
            .unwrap();
        ch::replace_scope(&pool, GITLAB, &repo.scope, &[mr(1), mr(2)], "now", true)
            .await
            .unwrap();
        let rows = ch::list_rows(&pool, GITLAB, true).await.unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.repo == "grp/sub/proj"));
        assert_eq!(ch::load_meta(&pool, GITLAB).await.unwrap().len(), 2);

        assert_eq!(
            ch::set_favorite(&pool, GITLAB, &repo, true).await.unwrap(),
            vec!["grp/sub/proj"]
        );
        assert_eq!(
            ch::load_favorites(&pool, GITLAB).await.unwrap(),
            vec!["grp/sub/proj"]
        );
        // GitHub's cache is a separate table.
        assert!(crate::db::github::list_prs(&pool, true)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn wipe_clears_rows_meta_host_and_favorites_only() {
        let (_d, pool) = pool().await;
        ch::replace_scope(&pool, GITLAB, "mine", &[mr(1)], "now", false)
            .await
            .unwrap();
        ch::set_favorite(&pool, GITLAB, &parse_project_path("a/b").unwrap(), true)
            .await
            .unwrap();
        crate::db::save_setting(&pool, GITLAB_HOST_KEY, "gitlab.example.com")
            .await
            .unwrap();
        crate::db::github::save_github_login(&pool, "octocat")
            .await
            .unwrap();

        wipe_gitlab_cache(&pool).await.unwrap();

        assert!(ch::list_rows(&pool, GITLAB, true).await.unwrap().is_empty());
        assert!(ch::load_meta(&pool, GITLAB).await.unwrap().is_empty());
        assert!(ch::load_favorites(&pool, GITLAB).await.unwrap().is_empty());
        assert_eq!(load_host(&pool).await.unwrap(), None);
        assert!(crate::db::github::load_github_login(&pool)
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn switching_host_resets_the_cache_and_stores_the_new_host() {
        let (_d, pool) = pool().await;
        ch::replace_scope(&pool, GITLAB, "mine", &[mr(1)], "now", false)
            .await
            .unwrap();
        switch_host(&pool, Some("gitlab.example.com"))
            .await
            .unwrap();
        assert!(ch::list_rows(&pool, GITLAB, true).await.unwrap().is_empty());
        assert_eq!(
            load_host(&pool).await.unwrap().as_deref(),
            Some("gitlab.example.com")
        );
        switch_host(&pool, None).await.unwrap();
        assert_eq!(load_host(&pool).await.unwrap(), None);
    }
}
