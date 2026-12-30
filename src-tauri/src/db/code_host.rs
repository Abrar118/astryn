//! Provider-neutral PR scope cache. Each code-host provider owns its own pair of
//! tables with identical columns (`github_prs`/`github_sync_meta`,
//! `bitbucket_prs`/`bitbucket_sync_meta`) and its own favorites setting; these
//! functions take a `PrTables` naming them. Table names are compile-time
//! constants, never user input, so formatting them into SQL is safe.

use std::collections::HashMap;

use sqlx::SqlitePool;

use crate::code_host::{parse_project_path, parse_repo_name, ParsedPr, RepositoryName, Reviewer};
use crate::issue_ref::issue_keys;

#[derive(Debug, Clone, Copy)]
pub struct PrTables {
    pub prs: &'static str,
    pub meta: &'static str,
    pub favorites_key: &'static str,
    /// Validates a repository name for this provider (GitLab admits nested groups).
    pub parse: fn(&str) -> Option<RepositoryName>,
}

pub const GITHUB: PrTables = PrTables {
    prs: "github_prs",
    meta: "github_sync_meta",
    favorites_key: "github_favorite_repos",
    parse: parse_repo_name,
};

pub const BITBUCKET: PrTables = PrTables {
    prs: "bitbucket_prs",
    meta: "bitbucket_sync_meta",
    favorites_key: "bitbucket_favorite_repos",
    parse: parse_repo_name,
};

pub const GITLAB: PrTables = PrTables {
    prs: "gitlab_mrs",
    meta: "gitlab_sync_meta",
    favorites_key: "gitlab_favorite_repos",
    parse: parse_project_path,
};

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct PrRow {
    pub id: String,
    pub bucket: String,
    pub repo: String,
    pub number: i64,
    pub title: Option<String>,
    pub draft: bool,
    pub mergeable: Option<String>,
    pub ci_status: Option<String>,
    pub review_decision: Option<String>,
    pub author_login: Option<String>,
    pub author_avatar: Option<String>,
    pub comment_count: Option<i64>,
    pub branch: Option<String>,
    pub base_branch: Option<String>,
    pub url: Option<String>,
    pub linear_identifier: Option<String>,
    pub linear_issue_id: Option<String>,
    pub updated_at: Option<String>,
    pub merged_at: Option<String>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub changed_files: Option<i64>,
    // Linear issue state, resolved via the read-time join (nullable).
    pub linear_state_name: Option<String>,
    pub linear_state_type: Option<String>,
    pub linear_state_color: Option<String>,
    pub linear_priority: Option<i64>,
    // Raw reviewers JSON from the column; parsed into `reviewers` after the query.
    #[serde(skip)]
    #[sqlx(rename = "reviewers")]
    pub reviewers_raw: Option<String>,
    #[sqlx(skip)]
    pub reviewers: Vec<Reviewer>,
    /// Synced Jira tickets named in the branch or title; filled by `link_jira`.
    #[sqlx(skip)]
    pub jira_issues: Vec<JiraRef>,
}

/// The Jira ticket a pull request belongs to, as much as a chip shows.
#[derive(Debug, Clone, PartialEq, serde::Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct JiraRef {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub state_name: Option<String>,
    pub state_type: String,
    pub state_color: String,
}

#[derive(Debug, serde::Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct SyncMeta {
    pub bucket: String,
    pub fetched_count: i64,
    pub truncated: bool,
    pub last_synced_at: Option<String>,
}

/// Atomically replace one scope's cached rows and its sync metadata: delete the
/// scope, insert the fetched set, upsert the meta — all in one transaction so a
/// partial write never empties the scope.
pub async fn replace_scope(
    pool: &SqlitePool,
    t: PrTables,
    bucket: &str,
    prs: &[ParsedPr],
    synced_at: &str,
    truncated: bool,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(&format!("DELETE FROM {} WHERE bucket = ?1", t.prs))
        .bind(bucket)
        .execute(&mut *tx)
        .await?;
    let insert = format!(
        "INSERT INTO {}
           (id, bucket, repo, number, title, draft, mergeable, ci_status, review_decision,
            author_login, author_avatar, comment_count, branch, base_branch, url,
            linear_identifier, updated_at, synced_at, merged_at, additions, deletions,
            changed_files, reviewers)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)",
        t.prs
    );
    for p in prs {
        sqlx::query(&insert)
            .bind(&p.id)
            .bind(bucket)
            .bind(&p.repo)
            .bind(p.number)
            .bind(&p.title)
            .bind(p.draft)
            .bind(&p.mergeable)
            .bind(&p.ci_status)
            .bind(&p.review_decision)
            .bind(&p.author_login)
            .bind(&p.author_avatar)
            .bind(p.comment_count)
            .bind(&p.branch)
            .bind(&p.base_branch)
            .bind(&p.url)
            .bind(&p.linear_identifier)
            .bind(&p.updated_at)
            .bind(synced_at)
            .bind(&p.merged_at)
            .bind(p.additions)
            .bind(p.deletions)
            .bind(p.changed_files)
            .bind(serde_json::to_string(&p.reviewers).ok())
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query(&format!(
        "INSERT INTO {} (bucket, fetched_count, truncated, last_synced_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(bucket) DO UPDATE SET
           fetched_count = excluded.fetched_count,
           truncated = excluded.truncated,
           last_synced_at = excluded.last_synced_at",
        t.meta
    ))
    .bind(bucket)
    .bind(prs.len() as i64)
    .bind(truncated)
    .bind(synced_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn list_rows(
    pool: &SqlitePool,
    t: PrTables,
    include_tracker: bool,
) -> Result<Vec<PrRow>, sqlx::Error> {
    // Without the tracker module the issues cache is not joined at all.
    let (linear_cols, linear_join) = if include_tracker {
        (
            "i.id AS linear_issue_id, i.state_name AS linear_state_name,
                i.state_type AS linear_state_type, i.state_color AS linear_state_color,
                i.priority AS linear_priority",
            "LEFT JOIN issues i ON i.identifier = p.linear_identifier",
        )
    } else {
        (
            "NULL AS linear_issue_id, NULL AS linear_state_name,
                NULL AS linear_state_type, NULL AS linear_state_color,
                NULL AS linear_priority",
            "",
        )
    };
    let sql = format!(
        "SELECT p.id, p.bucket, p.repo, p.number, p.title, p.draft, p.mergeable, p.ci_status,
                p.review_decision, p.author_login, p.author_avatar, p.comment_count, p.branch,
                p.base_branch, p.url, p.linear_identifier, p.updated_at,
                p.merged_at, p.additions, p.deletions, p.changed_files,
                {linear_cols},
                p.reviewers
         FROM {} p
         {linear_join}
         ORDER BY p.bucket, p.updated_at DESC",
        t.prs
    );
    let mut rows = sqlx::query_as::<_, PrRow>(&sql).fetch_all(pool).await?;
    for r in &mut rows {
        if let Some(json) = &r.reviewers_raw {
            r.reviewers = serde_json::from_str(json).unwrap_or_default();
        }
    }
    Ok(rows)
}

/// Fill each row's `jira_issues`. Jira and Linear keys look alike, so only
/// tickets Astryn has synced count. Matching on read also links rows cached
/// before their ticket arrived.
pub async fn link_jira(pool: &SqlitePool, rows: &mut [PrRow]) -> Result<(), sqlx::Error> {
    if rows.is_empty() {
        return Ok(());
    }
    let tickets: HashMap<String, JiraRef> = sqlx::query_as::<_, JiraRef>(
        "SELECT id, identifier, title, state_name, state_type, state_color FROM jira_issues",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|t| (t.identifier.to_uppercase(), t))
    .collect();
    for r in rows {
        let (branch, title) = (r.branch.as_deref(), r.title.as_deref());
        r.jira_issues = issue_keys(branch.unwrap_or(""), title.unwrap_or(""))
            .iter()
            .filter_map(|key| tickets.get(key).cloned())
            .collect();
    }
    Ok(())
}

pub async fn load_meta(pool: &SqlitePool, t: PrTables) -> Result<Vec<SyncMeta>, sqlx::Error> {
    sqlx::query_as::<_, SyncMeta>(&format!(
        "SELECT bucket, fetched_count, truncated, last_synced_at FROM {}",
        t.meta
    ))
    .fetch_all(pool)
    .await
}

pub async fn load_favorites(pool: &SqlitePool, t: PrTables) -> Result<Vec<String>, sqlx::Error> {
    let Some(json) = crate::db::load_setting(pool, t.favorites_key).await? else {
        return Ok(Vec::new());
    };
    let values: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
    let mut favorites = Vec::new();
    for value in values {
        let Some(repo) = (t.parse)(&value) else {
            continue;
        };
        if !favorites
            .iter()
            .any(|known: &String| known.eq_ignore_ascii_case(&repo.canonical))
        {
            favorites.push(repo.canonical);
        }
    }
    favorites.sort_by_key(|repo| repo.to_ascii_lowercase());
    Ok(favorites)
}

/// Add or remove a favorite; removing also deletes its re-fetchable repo scope.
pub async fn set_favorite(
    pool: &SqlitePool,
    t: PrTables,
    repo: &RepositoryName,
    favorite: bool,
) -> Result<Vec<String>, sqlx::Error> {
    let mut favorites = load_favorites(pool, t).await?;
    if favorite {
        if !favorites
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&repo.canonical))
        {
            favorites.push(repo.canonical.clone());
        }
    } else {
        favorites.retain(|known| !known.eq_ignore_ascii_case(&repo.canonical));
    }
    favorites.sort_by_key(|known| known.to_ascii_lowercase());
    let json = serde_json::to_string(&favorites).unwrap_or_else(|_| "[]".to_string());

    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(t.favorites_key)
    .bind(json)
    .execute(&mut *tx)
    .await?;
    if !favorite {
        sqlx::query(&format!("DELETE FROM {} WHERE bucket = ?1", t.prs))
            .bind(&repo.scope)
            .execute(&mut *tx)
            .await?;
        sqlx::query(&format!("DELETE FROM {} WHERE bucket = ?1", t.meta))
            .bind(&repo.scope)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(favorites)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn row(pool: &SqlitePool, t: PrTables, id: &str, branch: &str, title: &str) {
        sqlx::query(&format!(
            "INSERT INTO {} (id, bucket, repo, number, title, draft, branch, linear_identifier, synced_at)
             VALUES (?1, 'mine', 'o/r', 1, ?2, 0, ?3, ?4, 'now')",
            t.prs
        ))
        .bind(id)
        .bind(title)
        .bind(branch)
        .bind(crate::issue_ref::extract_linear_identifier(branch, title))
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn links_only_synced_jira_tickets_and_leaves_linear_alone() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        sqlx::query("INSERT INTO jira_issues (id, identifier, title, url, state_name, created_at, updated_at) VALUES
            ('jr_1','PROJ-12','Login','u','Doing','t','t'), ('jr_2','PROJ-13','Logout','u','Doing','t','t')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO issues (id, identifier, title, url, created_at, updated_at, synced_at) VALUES ('iss-1','ENG-9','x','u','t','t','t')")
            .execute(&pool).await.unwrap();

        for t in [GITHUB, GITLAB, BITBUCKET] {
            row(
                &pool,
                t,
                "1",
                "feature-2/proj-12-login",
                "Login and PROJ-13",
            )
            .await;
            row(&pool, t, "2", "fix/PROJ-12_again", "More login").await;
            row(&pool, t, "3", "release-2024", "PROJ-99 not synced").await;
            row(&pool, t, "4", "eng-9-widget", "Widget").await;
            let mut rows = list_rows(&pool, t, true).await.unwrap();
            link_jira(&pool, &mut rows).await.unwrap();
            let linked = |id: &str| {
                let r = rows.iter().find(|r| r.id == id).unwrap();
                let keys: Vec<&str> = r
                    .jira_issues
                    .iter()
                    .map(|j| j.identifier.as_str())
                    .collect();
                (keys, r.linear_issue_id.as_deref())
            };
            assert_eq!(linked("1"), (vec!["PROJ-12", "PROJ-13"], None));
            assert_eq!(linked("2"), (vec!["PROJ-12"], None));
            assert_eq!(linked("3"), (vec![], None));
            assert_eq!(linked("4"), (vec![], Some("iss-1")));
        }
    }
}
