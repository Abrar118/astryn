use serde::Serialize;
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::State;

use super::{AppState, CmdError};
use crate::db::github as gdb;
use crate::github::contributions::{contributions_query_body, parse_contributions, Contributions};
use crate::github::oauth::{self, OAuthError, OAuthToken, TokenPoll};
use crate::github::pr_detail::{build_pr_detail_body, parse_pr_detail, PrDetail};
use crate::github::pr_diff::{
    build_pr_diff_path, parse_pr_diff_page, PrDiff, PR_DIFF_MAX_FILES, PR_DIFF_MAX_PAGES,
    PR_DIFF_PAGE_SIZE,
};
use crate::github::prs::{
    build_search_body, parse_search_page, Bucket, PageInfo, ParsedPr, PAGE_SIZE, PER_BUCKET_CAP,
};
use crate::github::repositories::{
    build_repository_catalog_path, build_repository_search, parse_repository,
    parse_repository_catalog_page, RepositoryCatalog, REPOSITORY_CATALOG_MAX_PAGES,
    REPOSITORY_CATALOG_PAGE_SIZE,
};
use crate::github::{GitHubCredentialProvider, GitHubError};
use crate::secrets::SecretStore;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::fake::FakeGitHubCreds;
    use crate::github::prs::{Bucket, PageInfo, ParsedPr};
    use crate::github::repositories::parse_repository;
    use crate::secrets::fake::FakeSecretStore;
    use std::sync::Mutex;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    #[test]
    fn status_computation() {
        assert!(matches!(
            compute_github_status(false, None),
            GitHubStatus::NotConfigured
        ));
        assert!(matches!(
            compute_github_status(true, None),
            GitHubStatus::Unverified
        ));
        match compute_github_status(true, Some("octocat".into())) {
            GitHubStatus::Connected { login } => assert_eq!(login, "octocat"),
            _ => panic!("expected Connected"),
        }
    }

    #[tokio::test]
    async fn set_token_wipes_prior_github_state() {
        let (_d, pool) = pool().await;
        // Seed prior account's login so we can prove it is wiped.
        gdb::save_github_login(&pool, "olduser").await.unwrap();
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        let gen = AtomicU64::new(0);
        set_github_token_logic(store.clone(), &pool, &gen, "ghp_new".into())
            .await
            .unwrap();
        assert_eq!(gdb::load_github_login(&pool).await.unwrap(), None);
        assert_eq!(gen.load(Ordering::SeqCst), 1);
        assert_eq!(
            store.get(GITHUB_TOKEN_ACCOUNT).unwrap(),
            Some("ghp_new".into())
        );
    }

    #[tokio::test]
    async fn get_status_is_offline() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        assert!(matches!(
            get_github_status_logic(store.clone(), &pool).await.unwrap(),
            GitHubStatus::NotConfigured
        ));
        store.set(GITHUB_TOKEN_ACCOUNT, "ghp_x").unwrap();
        gdb::save_github_login(&pool, "octocat").await.unwrap();
        match get_github_status_logic(store, &pool).await.unwrap() {
            GitHubStatus::Connected { login } => assert_eq!(login, "octocat"),
            _ => panic!("expected Connected"),
        }
    }

    #[tokio::test]
    async fn test_connection_caches_login() {
        let (_d, pool) = pool().await;
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let status =
            test_github_connection_logic(creds, &pool, |_auth| async { Ok("octocat".to_string()) })
                .await
                .unwrap();
        assert!(matches!(status, GitHubStatus::Connected { .. }));
        assert_eq!(
            gdb::load_github_login(&pool).await.unwrap(),
            Some("octocat".into())
        );
    }

    fn page_pr(n: i64) -> ParsedPr {
        ParsedPr {
            id: format!("o/r#{n}"),
            repo: "o/r".into(),
            number: n,
            title: Some("t".into()),
            draft: false,
            mergeable: Some("mergeable".into()),
            ci_status: Some("success".into()),
            review_decision: None,
            author_login: Some("octocat".into()),
            author_avatar: None,
            comment_count: Some(0),
            branch: Some("b".into()),
            base_branch: Some("main".into()),
            url: Some("u".into()),
            linear_identifier: None,
            updated_at: Some("2026-06-20T00:00:00Z".into()),
            merged_at: None,
            additions: Some(1),
            deletions: Some(0),
            changed_files: Some(1),
            reviewers: Vec::new(),
        }
    }

    #[tokio::test]
    async fn sync_populates_all_buckets() {
        let (_d, pool) = pool().await;
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let gen = AtomicU64::new(0);
        let results = sync_github_prs_logic(creds, &pool, &gen, "now".into(), |_a, _q, _c| async {
            Ok((
                vec![page_pr(1)],
                PageInfo {
                    has_next_page: false,
                    end_cursor: None,
                },
            ))
        })
        .await
        .unwrap();
        assert_eq!(results.len(), 5);
        assert!(results.iter().all(|r| r.ok && !r.truncated));
        let dash = list_github_prs_logic(&pool, true).await.unwrap();
        assert_eq!(dash.prs.len(), 5); // one PR per bucket
        assert_eq!(dash.meta.len(), 5);
        assert!(dash.favorite_repos.is_empty());
    }

    #[tokio::test]
    async fn sync_populates_favorite_repository_scopes() {
        let (_d, pool) = pool().await;
        gdb::set_favorite_repo(&pool, &parse_repository("o/r").unwrap(), true)
            .await
            .unwrap();
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let gen = AtomicU64::new(0);

        let results =
            sync_github_prs_logic(creds, &pool, &gen, "now".into(), |_a, q, _c| async move {
                if q.starts_with("repo:o/r ") {
                    assert_eq!(q, "repo:o/r is:pr is:open sort:updated-desc");
                }
                Ok((
                    vec![page_pr(1)],
                    PageInfo {
                        has_next_page: false,
                        end_cursor: None,
                    },
                ))
            })
            .await
            .unwrap();

        assert_eq!(results.len(), 6);
        assert!(results
            .iter()
            .any(|result| result.bucket == "repo:o/r" && result.ok));
        let dashboard = list_github_prs_logic(&pool, true).await.unwrap();
        assert_eq!(dashboard.favorite_repos, vec!["o/r"]);
        assert_eq!(
            dashboard
                .prs
                .iter()
                .filter(|pr| pr.bucket == "repo:o/r")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn favorite_repository_sync_failure_preserves_its_cache() {
        let (_d, pool) = pool().await;
        gdb::set_favorite_repo(&pool, &parse_repository("o/r").unwrap(), true)
            .await
            .unwrap();
        gdb::replace_bucket(&pool, "repo:o/r", &[page_pr(7)], "old", false)
            .await
            .unwrap();
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let gen = AtomicU64::new(0);

        let results =
            sync_github_prs_logic(creds, &pool, &gen, "now".into(), |_a, q, _c| async move {
                if q.starts_with("repo:o/r ") {
                    Err(GitHubError::Network)
                } else {
                    Ok((
                        Vec::new(),
                        PageInfo {
                            has_next_page: false,
                            end_cursor: None,
                        },
                    ))
                }
            })
            .await
            .unwrap();

        assert!(results
            .iter()
            .any(|result| result.bucket == "repo:o/r" && !result.ok));
        let dashboard = list_github_prs_logic(&pool, true).await.unwrap();
        assert!(dashboard
            .prs
            .iter()
            .any(|pr| pr.bucket == "repo:o/r" && pr.number == 7));
    }

    #[tokio::test]
    async fn favorite_command_validates_and_persists_repository() {
        let (_d, pool) = pool().await;
        assert!(matches!(
            set_github_repo_favorite_logic(&pool, "not a repo".into(), true).await,
            Err(CmdError::InvalidInput)
        ));
        assert_eq!(
            set_github_repo_favorite_logic(&pool, "Owner/Repo".into(), true)
                .await
                .unwrap(),
            vec!["Owner/Repo"]
        );
    }

    #[tokio::test]
    async fn sync_failure_leaves_prior_cache() {
        let (_d, pool) = pool().await;
        // Pre-seed one bucket so we can prove a later failed sync preserves it.
        gdb::replace_bucket(&pool, "needs_review", &[page_pr(7)], "old", false)
            .await
            .unwrap();
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let gen = AtomicU64::new(0);
        let results = sync_github_prs_logic(creds, &pool, &gen, "now".into(), |_a, _q, _c| async {
            Err::<(Vec<ParsedPr>, PageInfo), _>(GitHubError::Network)
        })
        .await
        .unwrap();
        assert!(results.iter().all(|r| !r.ok));
        // A failed scope must carry why, not just which — the toast is otherwise
        // undiagnosable.
        assert!(results
            .iter()
            .all(|r| r.reason.as_deref() == Some("couldn't reach GitHub")));
        // The previously-cached needs_review PR survives the failed refresh.
        let dash = list_github_prs_logic(&pool, true).await.unwrap();
        assert_eq!(
            dash.prs
                .iter()
                .filter(|p| p.bucket == "needs_review")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn sync_caps_and_flags_truncation() {
        let (_d, pool) = pool().await;
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let gen = AtomicU64::new(0);
        let calls = Arc::new(Mutex::new(0u32));
        let calls2 = calls.clone();
        // Each call returns 100 distinct PRs, a CHANGING cursor, and claims more.
        sync_github_prs_logic(creds, &pool, &gen, "now".into(), move |_a, _q, _c| {
            let calls = calls2.clone();
            async move {
                let n = {
                    let mut g = calls.lock().unwrap();
                    let n = *g;
                    *g += 1;
                    n
                };
                let prs = (0..100).map(|i| page_pr((n * 100) as i64 + i)).collect();
                Ok((
                    prs,
                    PageInfo {
                        has_next_page: true,
                        end_cursor: Some(format!("c{n}")),
                    },
                ))
            }
        })
        .await
        .unwrap();
        let dash = list_github_prs_logic(&pool, true).await.unwrap();
        assert_eq!(dash.prs.len(), 1500); // capped at 300 per bucket × 5 buckets
        assert!(dash.meta.iter().all(|m| m.truncated));
    }

    #[tokio::test]
    async fn fetch_bucket_exact_300_is_not_truncated() {
        let calls = Arc::new(Mutex::new(0u32));
        let calls2 = calls.clone();
        // Three full pages (300), then the server reports no more pages.
        let (prs, truncated) = fetch_bucket("auth", Bucket::Mine, &move |_a, _q, _c| {
            let calls = calls2.clone();
            async move {
                let n = {
                    let mut g = calls.lock().unwrap();
                    let n = *g;
                    *g += 1;
                    n
                };
                let last = n == 2;
                let page = (0..100).map(|i| page_pr((n * 100) as i64 + i)).collect();
                Ok((
                    page,
                    PageInfo {
                        has_next_page: !last,
                        end_cursor: if last { None } else { Some(format!("c{n}")) },
                    },
                ))
            }
        })
        .await
        .unwrap();
        assert_eq!(prs.len(), 300);
        assert_eq!(truncated, false);
    }

    #[tokio::test]
    async fn fetch_bucket_more_than_300_is_truncated() {
        let calls = Arc::new(Mutex::new(0u32));
        let calls2 = calls.clone();
        // Three full pages (300) and the server still reports another page.
        let (prs, truncated) = fetch_bucket("auth", Bucket::Mine, &move |_a, _q, _c| {
            let calls = calls2.clone();
            async move {
                let n = {
                    let mut g = calls.lock().unwrap();
                    let n = *g;
                    *g += 1;
                    n
                };
                let page = (0..100).map(|i| page_pr((n * 100) as i64 + i)).collect();
                Ok((
                    page,
                    PageInfo {
                        has_next_page: true,
                        end_cursor: Some(format!("c{n}")),
                    },
                ))
            }
        })
        .await
        .unwrap();
        assert_eq!(prs.len(), 300);
        assert_eq!(truncated, true);
    }

    #[tokio::test]
    async fn fetch_bucket_repeated_cursor_is_malformed() {
        let err = fetch_bucket("auth", Bucket::Mine, &|_a, _q, _c| async {
            // Always claims more with the SAME cursor -> would loop forever.
            Ok((
                vec![page_pr(1)],
                PageInfo {
                    has_next_page: true,
                    end_cursor: Some("same".into()),
                },
            ))
        })
        .await;
        assert!(matches!(err, Err(GitHubError::Malformed)));
    }

    #[tokio::test]
    async fn fetch_bucket_missing_cursor_is_malformed() {
        let err = fetch_bucket("auth", Bucket::Mine, &|_a, _q, _c| async {
            Ok((
                vec![page_pr(1)],
                PageInfo {
                    has_next_page: true,
                    end_cursor: None,
                },
            ))
        })
        .await;
        assert!(matches!(err, Err(GitHubError::Malformed)));
    }

    #[tokio::test]
    async fn sync_aborts_and_writes_nothing_when_generation_changes() {
        let (_d, pool) = pool().await;
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let gen = AtomicU64::new(0);
        // Bump the generation mid-fetch (simulating a token swap) so the guard trips.
        let result = sync_github_prs_logic(creds, &pool, &gen, "now".into(), |_a, _q, _c| {
            gen.fetch_add(1, Ordering::SeqCst);
            async {
                Ok((
                    vec![page_pr(1)],
                    PageInfo {
                        has_next_page: false,
                        end_cursor: None,
                    },
                ))
            }
        })
        .await;
        assert!(matches!(result, Err(CmdError::WorkspaceChanged)));
        assert!(list_github_prs_logic(&pool, true)
            .await
            .unwrap()
            .prs
            .is_empty());
    }

    fn sample_contributions() -> Contributions {
        Contributions {
            total: 2125,
            weeks: vec![vec![crate::github::contributions::ContribDay {
                date: "2025-06-15".into(),
                count: 3,
                weekday: 0,
            }]],
        }
    }

    fn sample_pr_detail() -> serde_json::Value {
        serde_json::json!({
            "repository": {
                "pullRequest": {
                    "number": 1,
                    "title": "Detail",
                    "url": "https://github.com/o/r/pull/1",
                    "state": "OPEN",
                    "isDraft": false,
                    "mergeable": "MERGEABLE",
                    "reviewDecision": null,
                    "body": "",
                    "createdAt": "2026-07-20T10:00:00Z",
                    "updatedAt": "2026-07-26T10:00:00Z",
                    "additions": 1,
                    "deletions": 0,
                    "changedFiles": 1,
                    "headRefName": "feature",
                    "baseRefName": "main",
                    "repository": { "nameWithOwner": "o/r" },
                    "author": null,
                    "comments": { "totalCount": 0, "nodes": [] },
                    "reviews": { "totalCount": 0, "nodes": [] },
                    "commits": { "totalCount": 0, "nodes": [] },
                    "files": { "totalCount": 0, "nodes": [] },
                    "statusCheckRollup": null
                }
            }
        })
    }

    #[tokio::test]
    async fn pr_detail_logic_validates_builds_and_parses_the_request() {
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let generation = AtomicU64::new(0);
        let detail = get_github_pr_detail_logic(
            creds,
            &generation,
            "o/r".into(),
            1,
            |auth, body| async move {
                assert_eq!(auth, "Bearer x");
                assert_eq!(body["variables"]["owner"], "o");
                assert_eq!(body["variables"]["name"], "r");
                assert_eq!(body["variables"]["number"], 1);
                Ok(sample_pr_detail())
            },
        )
        .await
        .unwrap();
        assert_eq!(detail.title, "Detail");
    }

    #[tokio::test]
    async fn pr_detail_logic_rejects_invalid_input_without_fetching() {
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let generation = AtomicU64::new(0);
        let result = get_github_pr_detail_logic(
            creds,
            &generation,
            "not a repo".into(),
            0,
            |_auth, _body| async {
                panic!("invalid detail input must not fetch");
                #[allow(unreachable_code)]
                Ok(sample_pr_detail())
            },
        )
        .await;
        assert!(matches!(result, Err(CmdError::InvalidInput)));
    }

    fn sample_diff_file(path: &str) -> serde_json::Value {
        serde_json::json!({
            "filename": path,
            "status": "modified",
            "additions": 2,
            "deletions": 1,
            "changes": 3,
            "blob_url": format!("https://github.com/o/r/blob/head/{path}"),
            "patch": "@@ -1 +1,2 @@\n-old\n+new"
        })
    }

    #[tokio::test]
    async fn pr_diff_logic_paginates_rest_files() {
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let generation = AtomicU64::new(0);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();

        let diff =
            get_github_pr_diff_logic(creds, &generation, "o/r".into(), 42, move |auth, path| {
                assert_eq!(auth, "Bearer x");
                seen.lock().unwrap().push(path.clone());
                let page = if path.ends_with("page=1") {
                    (0..100)
                        .map(|index| sample_diff_file(&format!("src/{index}.ts")))
                        .collect()
                } else {
                    vec![sample_diff_file("src/final.ts")]
                };
                async move { Ok(serde_json::Value::Array(page)) }
            })
            .await
            .unwrap();

        assert_eq!(diff.repo, "o/r");
        assert_eq!(diff.number, 42);
        assert_eq!(diff.total_files, 101);
        assert!(!diff.truncated);
        assert_eq!(calls.lock().unwrap().len(), 2);
        assert_eq!(diff.files.last().unwrap().path, "src/final.ts");
    }

    #[tokio::test]
    async fn pr_diff_logic_stops_at_githubs_file_ceiling() {
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let generation = AtomicU64::new(0);
        let calls = Arc::new(AtomicU64::new(0));
        let seen = calls.clone();

        let diff =
            get_github_pr_diff_logic(creds, &generation, "o/r".into(), 42, move |_auth, _path| {
                seen.fetch_add(1, Ordering::SeqCst);
                let page = (0..100)
                    .map(|index| sample_diff_file(&format!("src/{index}.ts")))
                    .collect();
                async move { Ok(serde_json::Value::Array(page)) }
            })
            .await
            .unwrap();

        assert_eq!(diff.total_files, 3000);
        assert!(diff.truncated);
        assert_eq!(calls.load(Ordering::SeqCst), 30);
    }

    #[tokio::test]
    async fn pr_diff_logic_rejects_a_generation_change() {
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let generation = AtomicU64::new(0);

        let result =
            get_github_pr_diff_logic(creds, &generation, "o/r".into(), 42, |_auth, _path| {
                generation.fetch_add(1, Ordering::SeqCst);
                async { Ok(serde_json::Value::Array(Vec::new())) }
            })
            .await;

        assert!(matches!(result, Err(CmdError::WorkspaceChanged)));
    }

    #[tokio::test]
    async fn repository_catalog_logic_paginates_and_deduplicates_accessible_repositories() {
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let generation = AtomicU64::new(0);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();

        let catalog = list_github_repositories_logic(creds, &generation, move |auth, path| {
            assert_eq!(auth, "Bearer x");
            seen.lock().unwrap().push(path.clone());
            let page = if path.ends_with("page=1") {
                (0..100)
                    .map(|index| serde_json::json!({ "full_name": format!("Org/Repo{index}") }))
                    .collect()
            } else {
                vec![
                    serde_json::json!({ "full_name": "org/repo0" }),
                    serde_json::json!({ "full_name": "Viewer/Personal" }),
                ]
            };
            async move { Ok(serde_json::Value::Array(page)) }
        })
        .await
        .unwrap();

        assert_eq!(catalog.repositories.len(), 101);
        assert!(catalog.repositories.contains(&"Org/Repo0".to_string()));
        assert!(catalog
            .repositories
            .contains(&"Viewer/Personal".to_string()));
        assert!(!catalog.truncated);
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn repository_catalog_logic_rejects_a_generation_change() {
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let generation = AtomicU64::new(0);

        let result = list_github_repositories_logic(creds, &generation, |_auth, _path| {
            generation.fetch_add(1, Ordering::SeqCst);
            async { Ok(serde_json::Value::Array(Vec::new())) }
        })
        .await;

        assert!(matches!(result, Err(CmdError::WorkspaceChanged)));
    }

    #[tokio::test]
    async fn sync_contributions_stores_and_returns() {
        let (_d, pool) = pool().await;
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let gen = AtomicU64::new(0);
        let out = sync_github_contributions_logic(creds, &pool, &gen, |_auth| async {
            Ok(sample_contributions())
        })
        .await
        .unwrap();
        assert_eq!(out.total, 2125);
        // Persisted and readable offline.
        let cached = get_github_contributions_logic(&pool)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(cached, sample_contributions());
    }

    #[tokio::test]
    async fn get_contributions_is_none_before_sync() {
        let (_d, pool) = pool().await;
        assert_eq!(get_github_contributions_logic(&pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn sync_contributions_aborts_on_generation_change() {
        let (_d, pool) = pool().await;
        let creds: Arc<dyn GitHubCredentialProvider> =
            Arc::new(FakeGitHubCreds(Some("Bearer x".into())));
        let gen = AtomicU64::new(0);
        let result = sync_github_contributions_logic(creds, &pool, &gen, |_auth| {
            gen.fetch_add(1, Ordering::SeqCst);
            async { Ok(sample_contributions()) }
        })
        .await;
        assert!(matches!(result, Err(CmdError::WorkspaceChanged)));
        assert_eq!(get_github_contributions_logic(&pool).await.unwrap(), None);
    }

    const CID: &str = "Ov23liTestClient1";

    fn sample_device_code() -> oauth::DeviceCode {
        oauth::DeviceCode {
            device_code: "secret-device-code".into(),
            user_code: "WDJB-MJHT".into(),
            verification_uri: oauth::VERIFICATION_URI.into(),
            expires_in: 900,
            interval: 5,
        }
    }

    fn pending(code: &str) -> PendingSignIn {
        PendingSignIn {
            client_id: CID.into(),
            device_code: code.into(),
            interval: 5,
            expires_at: Instant::now() + Duration::from_secs(60),
        }
    }

    #[tokio::test]
    async fn start_resolves_client_id_and_hides_device_code() {
        let (_d, pool) = pool().await;
        assert!(matches!(
            resolve_client_id(&pool, None).await,
            Err(CmdError::InvalidInput)
        ));
        assert!(matches!(
            resolve_client_id(&pool, Some("   ".into())).await,
            Err(CmdError::InvalidInput)
        ));
        assert!(matches!(
            resolve_client_id(&pool, Some("bad".into())).await,
            Err(CmdError::InvalidInput)
        ));
        gdb::save_github_client_id(&pool, CID).await.unwrap();
        assert_eq!(resolve_client_id(&pool, None).await.unwrap(), CID);
        assert_eq!(
            resolve_client_id(&pool, Some("   ".into())).await.unwrap(),
            CID
        );

        let now = Instant::now();
        let (p, shown) = start_sign_in_logic(format!(" {CID} "), now, |cid| async move {
            assert_eq!(cid, CID);
            Ok(sample_device_code())
        })
        .await
        .unwrap();
        assert_eq!(p.device_code, "secret-device-code");
        assert_eq!(shown.user_code, "WDJB-MJHT");
        assert_eq!(shown.verification_uri, oauth::VERIFICATION_URI);
        assert!(!serde_json::to_string(&shown)
            .unwrap()
            .contains("secret-device-code"));

        let disabled = start_sign_in_logic(CID.into(), now, |_| async {
            Err(OAuthError::DeviceFlowDisabled)
        })
        .await;
        assert!(matches!(disabled, Err(CmdError::GitHubDeviceFlowDisabled)));
        let unknown = start_sign_in_logic(CID.into(), now, |_| async {
            Err(OAuthError::IncorrectClientCredentials)
        })
        .await;
        assert!(matches!(unknown, Err(CmdError::GitHubUnknownClient)));
    }

    #[test]
    fn poll_step_handles_slow_down_expiry_and_errors() {
        let now = Instant::now();
        let p = PendingSignIn {
            client_id: CID.into(),
            device_code: "d".into(),
            interval: 5,
            expires_at: now + Duration::from_secs(60),
        };
        assert!(matches!(
            poll_step(&p, now, TokenPoll::Pending),
            PollStep::Wait(5)
        ));
        assert!(matches!(
            poll_step(&p, now, TokenPoll::SlowDown(None)),
            PollStep::Wait(10)
        ));
        assert!(matches!(
            poll_step(&p, now, TokenPoll::SlowDown(Some(7))),
            PollStep::Wait(10)
        ));
        assert!(matches!(
            poll_step(&p, now, TokenPoll::SlowDown(Some(15))),
            PollStep::Wait(15)
        ));
        assert!(matches!(
            poll_step(&p, now, TokenPoll::Declined),
            PollStep::Fail(CmdError::GitHubDeclined)
        ));
        assert!(matches!(
            poll_step(&p, now, TokenPoll::Expired),
            PollStep::Fail(CmdError::GitHubCodeExpired)
        ));
        assert!(matches!(
            poll_step(&p, now, TokenPoll::DeviceFlowDisabled),
            PollStep::Fail(CmdError::GitHubDeviceFlowDisabled)
        ));
        assert!(matches!(
            poll_step(&p, now, TokenPoll::IncorrectClientCredentials),
            PollStep::Fail(CmdError::GitHubUnknownClient)
        ));
        assert!(matches!(
            poll_step(&p, now, TokenPoll::Failed),
            PollStep::Fail(CmdError::GitHubApi)
        ));
        let late = now + Duration::from_secs(61);
        assert!(matches!(
            poll_step(&p, late, TokenPoll::Pending),
            PollStep::Fail(CmdError::GitHubCodeExpired)
        ));
        assert!(matches!(
            poll_step(
                &p,
                late,
                TokenPoll::Granted(OAuthToken {
                    access_token: "t".into(),
                })
            ),
            PollStep::Fail(CmdError::GitHubCodeExpired)
        ));
    }

    #[test]
    fn poll_after_cancel_or_replace_is_dropped() {
        let mut slot: Option<PendingSignIn> = None;
        assert!(matches!(
            commit_poll(&mut slot, "old", PollStep::Wait(10)),
            Err(CmdError::GitHubApi)
        ));
        assert!(slot.is_none());

        let mut slot = Some(pending("new"));
        assert!(matches!(
            commit_poll(&mut slot, "old", PollStep::Fail(CmdError::GitHubDeclined)),
            Err(CmdError::GitHubApi)
        ));
        assert_eq!(slot.as_ref().unwrap().device_code, "new");
    }

    #[tokio::test]
    async fn grant_replaces_old_token_and_wipes_cache() {
        let (_d, pool) = pool().await;
        gdb::save_github_login(&pool, "olduser").await.unwrap();
        gdb::replace_bucket(&pool, "mine", &[page_pr(1)], "old", false)
            .await
            .unwrap();
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        store.set(GITHUB_TOKEN_ACCOUNT, "old-tok").unwrap();
        let gen = AtomicU64::new(0);
        let lock = tokio::sync::Mutex::new(());
        let pending_slot = tokio::sync::Mutex::new(Some(pending("dev-1")));

        let login = finish_sign_in_logic(
            store.clone(),
            &pool,
            &gen,
            &lock,
            &pending_slot,
            "dev-1",
            || true,
            OAuthToken {
                access_token: "new-tok".into(),
            },
            |auth| async move {
                assert_eq!(auth, "Bearer new-tok");
                Ok("octocat".into())
            },
        )
        .await
        .unwrap();

        assert_eq!(login, "octocat");
        assert_eq!(
            store.get(GITHUB_TOKEN_ACCOUNT).unwrap().as_deref(),
            Some("new-tok")
        );
        assert_eq!(
            gdb::load_github_login(&pool).await.unwrap().as_deref(),
            Some("octocat")
        );
        assert!(gdb::list_prs(&pool, true).await.unwrap().is_empty());
        assert_eq!(gen.load(Ordering::SeqCst), 1);
        assert!(pending_slot.lock().await.is_none());
    }

    #[tokio::test]
    async fn grant_after_cancel_or_module_off_stores_nothing() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        store.set(GITHUB_TOKEN_ACCOUNT, "old-tok").unwrap();
        gdb::save_github_login(&pool, "olduser").await.unwrap();
        let gen = AtomicU64::new(0);
        let lock = tokio::sync::Mutex::new(());
        let pending_slot = tokio::sync::Mutex::new(Some(pending("dev-1")));

        let cancelled = finish_sign_in_logic(
            store.clone(),
            &pool,
            &gen,
            &lock,
            &pending_slot,
            "dev-1",
            || true,
            OAuthToken {
                access_token: "new-tok".into(),
            },
            |_| async {
                *pending_slot.lock().await = None;
                Ok("octocat".into())
            },
        )
        .await;
        assert!(matches!(cancelled, Err(CmdError::GitHubApi)));
        assert_eq!(
            store.get(GITHUB_TOKEN_ACCOUNT).unwrap().as_deref(),
            Some("old-tok")
        );
        assert_eq!(
            gdb::load_github_login(&pool).await.unwrap().as_deref(),
            Some("olduser")
        );
        assert_eq!(gen.load(Ordering::SeqCst), 0);

        *pending_slot.lock().await = Some(pending("dev-2"));
        let disabled = finish_sign_in_logic(
            store.clone(),
            &pool,
            &gen,
            &lock,
            &pending_slot,
            "dev-2",
            || false,
            OAuthToken {
                access_token: "new-tok".into(),
            },
            |_| async { Ok("octocat".into()) },
        )
        .await;
        assert!(matches!(disabled, Err(CmdError::ModuleDisabled)));
        assert_eq!(
            store.get(GITHUB_TOKEN_ACCOUNT).unwrap().as_deref(),
            Some("old-tok")
        );
        assert_eq!(
            gdb::load_github_login(&pool).await.unwrap().as_deref(),
            Some("olduser")
        );
        assert_eq!(gen.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn failed_login_lookup_keeps_old_token() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        store.set(GITHUB_TOKEN_ACCOUNT, "old-tok").unwrap();
        gdb::save_github_login(&pool, "olduser").await.unwrap();
        let gen = AtomicU64::new(0);
        let lock = tokio::sync::Mutex::new(());
        let pending_slot = tokio::sync::Mutex::new(Some(pending("dev-1")));

        let res = finish_sign_in_logic(
            store.clone(),
            &pool,
            &gen,
            &lock,
            &pending_slot,
            "dev-1",
            || true,
            OAuthToken {
                access_token: "new-tok".into(),
            },
            |_| async { Err(GitHubError::Auth) },
        )
        .await;
        assert!(matches!(res, Err(CmdError::GitHubAuth)));
        assert_eq!(
            store.get(GITHUB_TOKEN_ACCOUNT).unwrap().as_deref(),
            Some("old-tok")
        );
        assert_eq!(
            gdb::load_github_login(&pool).await.unwrap().as_deref(),
            Some("olduser")
        );
        assert_eq!(gen.load(Ordering::SeqCst), 0);
        assert!(pending_slot.lock().await.is_none());
    }

    #[tokio::test]
    async fn clear_token_keeps_client_id() {
        let (_d, pool) = pool().await;
        let store: Arc<dyn SecretStore> = Arc::new(FakeSecretStore::default());
        store.set(GITHUB_TOKEN_ACCOUNT, "tok").unwrap();
        gdb::save_github_login(&pool, "octocat").await.unwrap();
        gdb::save_github_client_id(&pool, CID).await.unwrap();
        let gen = AtomicU64::new(0);

        clear_github_token_logic(store.clone(), &pool, &gen)
            .await
            .unwrap();
        assert_eq!(store.get(GITHUB_TOKEN_ACCOUNT).unwrap(), None);
        assert_eq!(gdb::load_github_login(&pool).await.unwrap(), None);
        assert_eq!(
            gdb::load_github_client_id(&pool).await.unwrap().as_deref(),
            Some(CID)
        );
    }
}

use super::GITHUB_TOKEN_ACCOUNT;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BucketSyncResult {
    pub bucket: String,
    pub ok: bool,
    pub truncated: bool,
    /// Why a scope failed, absent when it succeeded. Without this a failed scope
    /// reports only *which* queue broke, which is undiagnosable from the UI.
    pub reason: Option<String>,
}

/// Sanitized, user-facing reason a scope failed. Mirrors `CmdError`'s style: a
/// stable category, never raw transport or GraphQL diagnostics.
fn scope_failure_reason(err: &GitHubError) -> &'static str {
    match err {
        GitHubError::Network => "couldn't reach GitHub",
        GitHubError::Auth => {
            "GitHub no longer accepts the saved sign-in — connect again in Settings → GitHub"
        }
        GitHubError::Forbidden => {
            "GitHub refused access — check the organization's app access or SSO settings"
        }
        GitHubError::RateLimited(_) => "rate limited",
        GitHubError::Malformed => "unexpected response from GitHub",
        GitHubError::Server => "GitHub server error",
        GitHubError::Api(_) => "GitHub rejected the query",
    }
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PrDashboard {
    pub prs: Vec<gdb::PrRow>,
    pub meta: Vec<gdb::SyncMeta>,
    pub favorite_repos: Vec<String>,
}

/// Fetch one search scope to completion (or the cap), deduping by PR id.
async fn fetch_scope<F, Fut>(
    auth: &str,
    query: String,
    fetch_page: &F,
) -> Result<(Vec<ParsedPr>, bool), GitHubError>
where
    F: Fn(String, String, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<ParsedPr>, PageInfo), GitHubError>>,
{
    let mut acc: Vec<ParsedPr> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let (prs, page) = fetch_page(auth.to_string(), query.clone(), cursor.clone()).await?;
        for p in prs {
            if seen.insert(p.id.clone()) {
                acc.push(p);
            }
        }
        // A single page crossing the cap -> definitely truncated.
        if acc.len() > PER_BUCKET_CAP {
            acc.truncate(PER_BUCKET_CAP);
            return Ok((acc, true));
        }
        // Reached the cap exactly: trust the server's hasNextPage for truncation.
        if acc.len() == PER_BUCKET_CAP {
            return Ok((acc, page.has_next_page));
        }
        // Genuinely exhausted: not truncated.
        if !page.has_next_page {
            return Ok((acc, false));
        }
        // Must advance with a NEW, non-empty cursor, else the server is buggy and
        // we would loop forever (dedup hides the repeat) — treat as malformed.
        match page.end_cursor {
            Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
            _ => return Err(GitHubError::Malformed),
        }
    }
}

#[cfg(test)]
async fn fetch_bucket<F, Fut>(
    auth: &str,
    bucket: Bucket,
    fetch_page: &F,
) -> Result<(Vec<ParsedPr>, bool), GitHubError>
where
    F: Fn(String, String, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<ParsedPr>, PageInfo), GitHubError>>,
{
    fetch_scope(auth, bucket.search_query(), fetch_page).await
}

pub async fn sync_github_prs_logic<F, Fut>(
    credentials: Arc<dyn GitHubCredentialProvider>,
    pool: &SqlitePool,
    generation: &AtomicU64,
    now: String,
    fetch_page: F,
) -> Result<Vec<BucketSyncResult>, CmdError>
where
    F: Fn(String, String, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<(Vec<ParsedPr>, PageInfo), GitHubError>>,
{
    let c = credentials.clone();
    let auth = tokio::task::spawn_blocking(move || c.authorization())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?
        .ok_or(CmdError::GitHubNotConfigured)?;
    let gen0 = generation.load(Ordering::SeqCst);
    let mut results = Vec::new();
    let mut scopes: Vec<(String, String)> = Bucket::all()
        .iter()
        .map(|bucket| (bucket.key().to_string(), bucket.search_query()))
        .collect();
    let favorites = gdb::load_favorite_repos(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    for favorite in &favorites {
        if let Ok(repo) = parse_repository(favorite) {
            scopes.push((repo.scope.clone(), build_repository_search(&repo)));
        }
    }

    // Every scope is its own search, so ask for them all at once.
    let fetched = futures_util::future::join_all(scopes.into_iter().map(|(scope, query)| {
        let (auth, fetch_page) = (&auth, &fetch_page);
        async move { (scope, fetch_scope(auth, query, fetch_page).await) }
    }))
    .await;

    for (scope, result) in fetched {
        match result {
            Ok((prs, truncated)) => {
                // Abort the whole sync if the credential changed mid-flight: a
                // partial (shortened) summary is ambiguous, so surface an error
                // and write nothing further.
                if generation.load(Ordering::SeqCst) != gen0 {
                    return Err(CmdError::WorkspaceChanged);
                }
                gdb::replace_bucket(pool, &scope, &prs, &now, truncated)
                    .await
                    .map_err(|_| CmdError::Internal)?;
                results.push(BucketSyncResult {
                    bucket: scope,
                    ok: true,
                    truncated,
                    reason: None,
                });
            }
            Err(err) => {
                results.push(BucketSyncResult {
                    bucket: scope,
                    ok: false,
                    truncated: false,
                    reason: Some(scope_failure_reason(&err).to_string()),
                });
            }
        }
    }
    Ok(results)
}

/// Every code host's list gains its Jira tickets here, while the Jira module is on.
pub(super) async fn link_jira_if_on(
    state: &AppState,
    prs: &mut [gdb::PrRow],
) -> Result<(), CmdError> {
    if !state.module_active(crate::modules::ModuleId::Jira) {
        return Ok(());
    }
    crate::db::code_host::link_jira(&state.pool, prs)
        .await
        .map_err(|_| CmdError::Internal)
}

pub async fn list_github_prs_logic(
    pool: &SqlitePool,
    include_tracker: bool,
) -> Result<PrDashboard, CmdError> {
    let prs = gdb::list_prs(pool, include_tracker)
        .await
        .map_err(|_| CmdError::Internal)?;
    let meta = gdb::load_sync_meta(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    let favorite_repos = gdb::load_favorite_repos(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(PrDashboard {
        prs,
        meta,
        favorite_repos,
    })
}

pub async fn set_github_repo_favorite_logic(
    pool: &SqlitePool,
    repo: String,
    favorite: bool,
) -> Result<Vec<String>, CmdError> {
    let repo = parse_repository(&repo).map_err(|_| CmdError::InvalidInput)?;
    gdb::set_favorite_repo(pool, &repo, favorite)
        .await
        .map_err(|_| CmdError::Internal)
}

pub async fn list_github_repositories_logic<F, Fut>(
    credentials: Arc<dyn GitHubCredentialProvider>,
    generation: &AtomicU64,
    fetch: F,
) -> Result<RepositoryCatalog, CmdError>
where
    F: Fn(String, String) -> Fut,
    Fut: std::future::Future<Output = Result<serde_json::Value, GitHubError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let c = credentials.clone();
    let auth = tokio::task::spawn_blocking(move || c.authorization())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?
        .ok_or(CmdError::GitHubNotConfigured)?;

    let mut repositories = Vec::new();
    let mut seen = HashSet::new();
    let mut truncated = false;
    for page in 1..=REPOSITORY_CATALOG_MAX_PAGES {
        let path = build_repository_catalog_path(page).map_err(CmdError::from)?;
        let value = fetch(auth.clone(), path).await.map_err(CmdError::from)?;
        if generation.load(Ordering::SeqCst) != gen0 {
            return Err(CmdError::WorkspaceChanged);
        }
        let page_repositories = parse_repository_catalog_page(&value).map_err(CmdError::from)?;
        let page_len = page_repositories.len();
        if page_len > REPOSITORY_CATALOG_PAGE_SIZE {
            return Err(CmdError::Internal);
        }
        for repository in page_repositories {
            if seen.insert(repository.to_ascii_lowercase()) {
                repositories.push(repository);
            }
        }
        if page_len < REPOSITORY_CATALOG_PAGE_SIZE {
            break;
        }
        if page == REPOSITORY_CATALOG_MAX_PAGES {
            truncated = true;
        }
    }
    repositories.sort_by(|left, right| {
        left.to_ascii_lowercase()
            .cmp(&right.to_ascii_lowercase())
            .then_with(|| left.cmp(right))
    });

    Ok(RepositoryCatalog {
        repositories,
        truncated,
    })
}

pub async fn get_github_pr_detail_logic<F, Fut>(
    credentials: Arc<dyn GitHubCredentialProvider>,
    generation: &AtomicU64,
    repo: String,
    number: i64,
    fetch: F,
) -> Result<PrDetail, CmdError>
where
    F: FnOnce(String, serde_json::Value) -> Fut,
    Fut: std::future::Future<Output = Result<serde_json::Value, GitHubError>>,
{
    let repo = parse_repository(&repo).map_err(|_| CmdError::InvalidInput)?;
    if number <= 0 || number > i32::MAX as i64 {
        return Err(CmdError::InvalidInput);
    }
    let body = build_pr_detail_body(&repo, number).map_err(|_| CmdError::InvalidInput)?;
    let gen0 = generation.load(Ordering::SeqCst);
    let c = credentials.clone();
    let auth = tokio::task::spawn_blocking(move || c.authorization())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?
        .ok_or(CmdError::GitHubNotConfigured)?;
    let data = fetch(auth, body).await.map_err(CmdError::from)?;
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    parse_pr_detail(&data).map_err(CmdError::from)
}

pub async fn get_github_pr_diff_logic<F, Fut>(
    credentials: Arc<dyn GitHubCredentialProvider>,
    generation: &AtomicU64,
    repo: String,
    number: i64,
    fetch: F,
) -> Result<PrDiff, CmdError>
where
    F: Fn(String, String) -> Fut,
    Fut: std::future::Future<Output = Result<serde_json::Value, GitHubError>>,
{
    let repo = parse_repository(&repo).map_err(|_| CmdError::InvalidInput)?;
    if number <= 0 || number > i32::MAX as i64 {
        return Err(CmdError::InvalidInput);
    }
    let gen0 = generation.load(Ordering::SeqCst);
    let c = credentials.clone();
    let auth = tokio::task::spawn_blocking(move || c.authorization())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?
        .ok_or(CmdError::GitHubNotConfigured)?;

    let mut files = Vec::new();
    let mut truncated = false;
    for page in 1..=PR_DIFF_MAX_PAGES {
        let path = build_pr_diff_path(&repo, number, page).map_err(|_| CmdError::InvalidInput)?;
        let value = fetch(auth.clone(), path).await.map_err(CmdError::from)?;
        if generation.load(Ordering::SeqCst) != gen0 {
            return Err(CmdError::WorkspaceChanged);
        }
        let mut page_files = parse_pr_diff_page(&value).map_err(CmdError::from)?;
        let page_len = page_files.len();
        if page_len > PR_DIFF_PAGE_SIZE {
            return Err(CmdError::Internal);
        }
        files.append(&mut page_files);
        if page_len < PR_DIFF_PAGE_SIZE {
            break;
        }
        if page == PR_DIFF_MAX_PAGES {
            truncated = true;
        }
    }
    files.truncate(PR_DIFF_MAX_FILES);
    let total_files = files.len();

    Ok(PrDiff {
        repo: repo.canonical,
        number,
        files,
        total_files,
        truncated,
    })
}

fn now_iso() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

#[tauri::command]
pub async fn sync_github_prs(
    state: State<'_, AppState>,
) -> Result<Vec<BucketSyncResult>, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let _g = state.github_lock.lock().await;
    let client = state.github.clone();
    sync_github_prs_logic(
        state.github_credentials.clone(),
        &state.pool,
        &state.github_generation,
        now_iso(),
        move |auth, query, cursor| {
            let client = client.clone();
            async move {
                let body = build_search_body(&query, PAGE_SIZE, cursor.as_deref());
                let data = client.graphql(&auth, body).await?;
                parse_search_page(&data)
            }
        },
    )
    .await
}

#[tauri::command]
pub async fn list_github_prs(state: State<'_, AppState>) -> Result<PrDashboard, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let include_tracker = state.capability(crate::modules::Capability::Tracker);
    let mut dashboard = list_github_prs_logic(&state.pool, include_tracker).await?;
    link_jira_if_on(&state, &mut dashboard.prs).await?;
    Ok(dashboard)
}

#[tauri::command]
pub async fn set_github_repo_favorite(
    state: State<'_, AppState>,
    repo: String,
    favorite: bool,
) -> Result<Vec<String>, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let _g = state.github_lock.lock().await;
    set_github_repo_favorite_logic(&state.pool, repo, favorite).await
}

#[tauri::command]
pub async fn list_github_repositories(
    state: State<'_, AppState>,
) -> Result<RepositoryCatalog, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let client = state.github.clone();
    list_github_repositories_logic(
        state.github_credentials.clone(),
        &state.github_generation,
        move |auth, path| {
            let client = client.clone();
            async move { client.rest_get(&auth, &path).await }
        },
    )
    .await
}

#[tauri::command]
pub async fn get_github_pr_detail(
    state: State<'_, AppState>,
    repo: String,
    number: i64,
) -> Result<PrDetail, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let client = state.github.clone();
    get_github_pr_detail_logic(
        state.github_credentials.clone(),
        &state.github_generation,
        repo,
        number,
        move |auth, body| async move { client.graphql(&auth, body).await },
    )
    .await
}

#[tauri::command]
pub async fn get_github_pr_diff(
    state: State<'_, AppState>,
    repo: String,
    number: i64,
) -> Result<PrDiff, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let client = state.github.clone();
    get_github_pr_diff_logic(
        state.github_credentials.clone(),
        &state.github_generation,
        repo,
        number,
        move |auth, path| {
            let client = client.clone();
            async move { client.rest_get(&auth, &path).await }
        },
    )
    .await
}

/// Offline read of the cached contribution calendar (`None` until first sync).
pub async fn get_github_contributions_logic(
    pool: &SqlitePool,
) -> Result<Option<Contributions>, CmdError> {
    match gdb::load_contributions_json(pool)
        .await
        .map_err(|_| CmdError::Internal)?
    {
        Some(json) => Ok(Some(
            serde_json::from_str(&json).map_err(|_| CmdError::Internal)?,
        )),
        None => Ok(None),
    }
}

pub async fn sync_github_contributions_logic<F, Fut>(
    credentials: Arc<dyn GitHubCredentialProvider>,
    pool: &SqlitePool,
    generation: &AtomicU64,
    fetch: F,
) -> Result<Contributions, CmdError>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<Contributions, GitHubError>>,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let c = credentials.clone();
    let auth = tokio::task::spawn_blocking(move || c.authorization())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?
        .ok_or(CmdError::GitHubNotConfigured)?;
    let contribs = fetch(auth).await?;
    // Abort if the credential changed mid-fetch (token swap) — write nothing.
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    let json = serde_json::to_string(&contribs).map_err(|_| CmdError::Internal)?;
    gdb::save_contributions_json(pool, &json)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(contribs)
}

async fn fetch_contributions(
    client: &crate::github::GitHubClient,
    auth: String,
) -> Result<Contributions, GitHubError> {
    let data = client.graphql(&auth, contributions_query_body()).await?;
    parse_contributions(&data)
}

#[tauri::command]
pub async fn get_github_contributions(
    state: State<'_, AppState>,
) -> Result<Option<Contributions>, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    get_github_contributions_logic(&state.pool).await
}

#[tauri::command]
pub async fn sync_github_contributions(
    state: State<'_, AppState>,
) -> Result<Contributions, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let _g = state.github_lock.lock().await;
    let client = state.github.clone();
    sync_github_contributions_logic(
        state.github_credentials.clone(),
        &state.pool,
        &state.github_generation,
        move |auth| async move { fetch_contributions(&client, auth).await },
    )
    .await
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GitHubStatus {
    NotConfigured,
    Unverified,
    Connected { login: String },
}

pub fn compute_github_status(has_token: bool, login: Option<String>) -> GitHubStatus {
    match (has_token, login) {
        (false, _) => GitHubStatus::NotConfigured,
        (true, Some(login)) => GitHubStatus::Connected { login },
        (true, None) => GitHubStatus::Unverified,
    }
}

pub async fn set_github_token_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    generation: &AtomicU64,
    token: String,
) -> Result<(), CmdError> {
    // Wipe + bump FIRST so a later keyring failure leaves an empty cache (safe),
    // never the new token paired with the previous account's data.
    gdb::wipe_github_cache(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    generation.fetch_add(1, Ordering::SeqCst);
    let s = store.clone();
    tokio::task::spawn_blocking(move || s.set(GITHUB_TOKEN_ACCOUNT, &token))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?;
    Ok(())
}

pub async fn clear_github_token_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    generation: &AtomicU64,
) -> Result<(), CmdError> {
    gdb::wipe_github_cache(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    generation.fetch_add(1, Ordering::SeqCst);
    let s = store.clone();
    tokio::task::spawn_blocking(move || s.delete(GITHUB_TOKEN_ACCOUNT))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?;
    Ok(())
}

pub async fn get_github_status_logic(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
) -> Result<GitHubStatus, CmdError> {
    let s = store.clone();
    let has_token = tokio::task::spawn_blocking(move || s.get(GITHUB_TOKEN_ACCOUNT))
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?
        .is_some();
    let login = gdb::load_github_login(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(compute_github_status(has_token, login))
}

pub async fn test_github_connection_logic<F, Fut>(
    credentials: Arc<dyn GitHubCredentialProvider>,
    pool: &SqlitePool,
    fetch_login: F,
) -> Result<GitHubStatus, CmdError>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<String, GitHubError>>,
{
    let c = credentials.clone();
    let auth = tokio::task::spawn_blocking(move || c.authorization())
        .await
        .map_err(|_| CmdError::Internal)?
        .map_err(|_| CmdError::SecretStore)?
        .ok_or(CmdError::GitHubNotConfigured)?;
    let login = fetch_login(auth).await?;
    gdb::save_github_login(pool, &login)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(GitHubStatus::Connected { login })
}

/// GraphQL `viewer { login }` against the live client.
async fn fetch_viewer_login(
    client: &crate::github::GitHubClient,
    auth: String,
) -> Result<String, GitHubError> {
    let body = serde_json::json!({ "query": "query{ viewer { login } }" });
    let data = client.graphql(&auth, body).await?;
    data.get("viewer")
        .and_then(|v| v.get("login"))
        .and_then(|l| l.as_str())
        .map(Into::into)
        .ok_or(GitHubError::Malformed)
}

/// What the user needs to finish GitHub device-code sign-in. The secret
/// `device_code` stays in Rust.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GitHubDeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: i64,
    pub interval: i64,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GitHubSignInPoll {
    Pending { interval: i64 },
    Connected { login: String },
}

/// An in-progress GitHub device-code sign-in, held in memory only.
/// Intentionally does NOT derive `Debug` because it holds `device_code`.
#[derive(Clone)]
pub struct PendingSignIn {
    pub client_id: String,
    pub device_code: String,
    pub interval: i64,
    pub expires_at: Instant,
}

/// What to do after one poll of `/login/oauth/access_token`. Intentionally does
/// NOT derive `Debug` because `Granted` carries the access token.
pub enum PollStep {
    Wait(i64),
    Granted(OAuthToken),
    Fail(CmdError),
}

pub fn map_oauth_err(e: OAuthError) -> CmdError {
    match e {
        OAuthError::Network | OAuthError::Server => CmdError::Network,
        OAuthError::RateLimited => CmdError::RateLimited,
        OAuthError::DeviceFlowDisabled => CmdError::GitHubDeviceFlowDisabled,
        OAuthError::IncorrectClientCredentials => CmdError::GitHubUnknownClient,
        OAuthError::Malformed | OAuthError::Failed => CmdError::GitHubApi,
    }
}

pub async fn resolve_client_id(
    pool: &SqlitePool,
    provided: Option<String>,
) -> Result<String, CmdError> {
    let candidate = match provided
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        Some(id) => id,
        None => gdb::load_github_client_id(pool)
            .await
            .map_err(|_| CmdError::Internal)?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or(CmdError::InvalidInput)?,
    };
    if !oauth::valid_client_id(&candidate) {
        return Err(CmdError::InvalidInput);
    }
    Ok(candidate)
}

pub async fn start_sign_in_logic<F, Fut>(
    client_id: String,
    now: Instant,
    request: F,
) -> Result<(PendingSignIn, GitHubDeviceCode), CmdError>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<oauth::DeviceCode, OAuthError>>,
{
    let client_id = client_id.trim().to_string();
    if !oauth::valid_client_id(&client_id) {
        return Err(CmdError::InvalidInput);
    }
    let code = request(client_id.clone()).await.map_err(map_oauth_err)?;
    let expires_in = code.expires_in.clamp(0, 86_400);
    let expires_at = now
        .checked_add(Duration::from_secs(expires_in as u64))
        .unwrap_or(now);
    let pending = PendingSignIn {
        client_id,
        device_code: code.device_code,
        interval: code.interval,
        expires_at,
    };
    let shown = GitHubDeviceCode {
        user_code: code.user_code,
        verification_uri: code.verification_uri,
        expires_in,
        interval: code.interval,
    };
    Ok((pending, shown))
}

pub fn poll_step(pending: &PendingSignIn, now: Instant, outcome: TokenPoll) -> PollStep {
    if now >= pending.expires_at {
        return PollStep::Fail(CmdError::GitHubCodeExpired);
    }
    match outcome {
        TokenPoll::Pending => PollStep::Wait(pending.interval),
        // RFC 8628 / GitHub: slow_down adds 5 seconds, or uses the body's interval if larger.
        TokenPoll::SlowDown(server_interval) => {
            let bumped = pending.interval.saturating_add(5);
            let next = server_interval.map_or(bumped, |s| s.max(bumped));
            PollStep::Wait(next)
        }
        TokenPoll::Granted(token) => PollStep::Granted(token),
        TokenPoll::Declined => PollStep::Fail(CmdError::GitHubDeclined),
        TokenPoll::Expired => PollStep::Fail(CmdError::GitHubCodeExpired),
        TokenPoll::DeviceFlowDisabled => PollStep::Fail(CmdError::GitHubDeviceFlowDisabled),
        TokenPoll::IncorrectClientCredentials => PollStep::Fail(CmdError::GitHubUnknownClient),
        TokenPoll::Failed => PollStep::Fail(CmdError::GitHubApi),
    }
}

/// Apply a Wait or Fail poll step only if the slot still holds the device code
/// that was polled.
pub fn commit_poll(
    slot: &mut Option<PendingSignIn>,
    device_code: &str,
    step: PollStep,
) -> Result<i64, CmdError> {
    let current = match slot.as_mut() {
        Some(p) if p.device_code == device_code => p,
        _ => return Err(CmdError::GitHubApi),
    };
    match step {
        PollStep::Wait(interval) => {
            current.interval = interval;
            Ok(interval)
        }
        PollStep::Fail(err) => {
            *slot = None;
            Err(err)
        }
        PollStep::Granted(_) => Err(CmdError::Internal),
    }
}

fn take_matching_pending(
    slot: &mut Option<PendingSignIn>,
    device_code: &str,
) -> Result<(), CmdError> {
    match slot.as_ref() {
        Some(p) if p.device_code == device_code => {
            *slot = None;
            Ok(())
        }
        _ => Err(CmdError::GitHubApi),
    }
}

/// Verify the granted token with `viewer { login }` BEFORE storing it, then
/// under `github_lock` confirm the sign-in is still current and the module is
/// still on before wiping the old cache and saving the new token and login.
#[allow(clippy::too_many_arguments)]
pub async fn finish_sign_in_logic<F, Fut>(
    store: Arc<dyn SecretStore>,
    pool: &SqlitePool,
    generation: &AtomicU64,
    github_lock: &tokio::sync::Mutex<()>,
    pending_slot: &tokio::sync::Mutex<Option<PendingSignIn>>,
    device_code: &str,
    module_active: impl Fn() -> bool,
    token: OAuthToken,
    fetch_login: F,
) -> Result<String, CmdError>
where
    F: FnOnce(String) -> Fut,
    Fut: std::future::Future<Output = Result<String, GitHubError>>,
{
    let login = match fetch_login(format!("Bearer {}", token.access_token)).await {
        Ok(login) => login,
        Err(err) => {
            let mut slot = pending_slot.lock().await;
            if slot.as_ref().is_some_and(|p| p.device_code == device_code) {
                *slot = None;
            }
            return Err(CmdError::from(err));
        }
    };
    let _g = github_lock.lock().await;
    if !module_active() {
        return Err(CmdError::ModuleDisabled);
    }
    {
        let mut slot = pending_slot.lock().await;
        take_matching_pending(&mut slot, device_code)?;
    }
    set_github_token_logic(store, pool, generation, token.access_token).await?;
    gdb::save_github_login(pool, &login)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(login)
}

#[tauri::command]
pub async fn get_github_client_id(state: State<'_, AppState>) -> Result<Option<String>, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    gdb::load_github_client_id(&state.pool)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn start_github_sign_in(
    state: State<'_, AppState>,
    client_id: Option<String>,
) -> Result<GitHubDeviceCode, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let resolved = resolve_client_id(&state.pool, client_id).await?;
    let oauth_client = oauth::GitHubOAuthClient::new().map_err(map_oauth_err)?;
    let (pending, shown) = start_sign_in_logic(resolved, Instant::now(), |cid| async move {
        oauth_client.request_device_code(&cid).await
    })
    .await?;
    state.require(crate::modules::ModuleId::Github)?;
    // Save only after GitHub accepted the client ID and returned a device code.
    gdb::save_github_client_id(&state.pool, &pending.client_id)
        .await
        .map_err(|_| CmdError::Internal)?;
    *state.github_pending.lock().await = Some(pending);
    Ok(shown)
}

#[tauri::command]
pub async fn poll_github_sign_in(state: State<'_, AppState>) -> Result<GitHubSignInPoll, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let pending = state
        .github_pending
        .lock()
        .await
        .clone()
        .ok_or(CmdError::GitHubApi)?;
    let outcome = if Instant::now() >= pending.expires_at {
        TokenPoll::Expired
    } else {
        let oauth_client = oauth::GitHubOAuthClient::new().map_err(map_oauth_err)?;
        match oauth_client
            .poll_access_token(&pending.client_id, &pending.device_code)
            .await
        {
            Ok(poll) => poll,
            Err(err @ (OAuthError::Network | OAuthError::Server | OAuthError::RateLimited)) => {
                if Instant::now() >= pending.expires_at {
                    return match commit_poll(
                        &mut *state.github_pending.lock().await,
                        &pending.device_code,
                        PollStep::Fail(CmdError::GitHubCodeExpired),
                    ) {
                        Ok(_) => Err(CmdError::GitHubCodeExpired),
                        Err(e) => Err(e),
                    };
                }
                return Err(map_oauth_err(err));
            }
            Err(err) => {
                return match commit_poll(
                    &mut *state.github_pending.lock().await,
                    &pending.device_code,
                    PollStep::Fail(map_oauth_err(err)),
                ) {
                    Ok(_) => Err(CmdError::GitHubApi),
                    Err(e) => Err(e),
                };
            }
        }
    };
    let step = poll_step(&pending, Instant::now(), outcome);
    match step {
        PollStep::Wait(_) | PollStep::Fail(_) => {
            let interval = commit_poll(
                &mut *state.github_pending.lock().await,
                &pending.device_code,
                step,
            )?;
            Ok(GitHubSignInPoll::Pending { interval })
        }
        PollStep::Granted(token) => {
            let still_current = state
                .github_pending
                .lock()
                .await
                .as_ref()
                .is_some_and(|p| p.device_code == pending.device_code);
            if !still_current {
                return Err(CmdError::GitHubApi);
            }
            let client = state.github.clone();
            let login = finish_sign_in_logic(
                state.secret_store.clone(),
                &state.pool,
                &state.github_generation,
                &state.github_lock,
                &state.github_pending,
                &pending.device_code,
                || state.module_active(crate::modules::ModuleId::Github),
                token,
                move |auth| async move { fetch_viewer_login(&client, auth).await },
            )
            .await?;
            Ok(GitHubSignInPoll::Connected { login })
        }
    }
}

#[tauri::command]
pub async fn cancel_github_sign_in(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    *state.github_pending.lock().await = None;
    Ok(())
}

#[tauri::command]
pub async fn set_github_token(state: State<'_, AppState>, token: String) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let _g = state.github_lock.lock().await;
    *state.github_pending.lock().await = None;
    set_github_token_logic(
        state.secret_store.clone(),
        &state.pool,
        &state.github_generation,
        token,
    )
    .await
}

#[tauri::command]
pub async fn clear_github_token(state: State<'_, AppState>) -> Result<(), CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let _g = state.github_lock.lock().await;
    *state.github_pending.lock().await = None;
    clear_github_token_logic(
        state.secret_store.clone(),
        &state.pool,
        &state.github_generation,
    )
    .await
}

#[tauri::command]
pub async fn get_github_status(state: State<'_, AppState>) -> Result<GitHubStatus, CmdError> {
    get_github_status_logic(state.secret_store.clone(), &state.pool).await
}

#[tauri::command]
pub async fn test_github_connection(state: State<'_, AppState>) -> Result<GitHubStatus, CmdError> {
    state.require(crate::modules::ModuleId::Github)?;
    let _g = state.github_lock.lock().await;
    let client = state.github.clone();
    test_github_connection_logic(
        state.github_credentials.clone(),
        &state.pool,
        move |auth| async move { fetch_viewer_login(&client, auth).await },
    )
    .await
}
