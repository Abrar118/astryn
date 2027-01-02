use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::path::Path;

pub mod bitbucket;
pub mod code_host;
pub mod doc_links;
pub mod docs;
pub mod github;
pub mod gitlab;
pub mod gmail;
pub mod google;
pub mod google_chat;
pub mod google_drive;
pub mod google_tasks;
pub mod issues;
pub mod jira;
pub mod slack;
pub mod teams;

pub async fn init_pool(db_path: &Path) -> Result<SqlitePool, sqlx::Error> {
    // Fail loudly if the data directory cannot be created (no silent .ok()).
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).map_err(sqlx::Error::Io)?;
    }
    let opts = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await?;
    sqlx::migrate!("./migrations").run(&pool).await?;
    Ok(pool)
}

const VIEWER_NAME_KEY: &str = "linear_viewer_name";

// Identity setting keys — used by save_identity / load_me / load_org_id.
const VIEWER_ID_KEY: &str = "linear_viewer_id";
const ORG_ID_KEY: &str = "linear_org_id";
const ORG_NAME_KEY: &str = "linear_org_name";
const ORG_URL_KEY_KEY: &str = "linear_org_url_key";

/// Generic key-value write.
pub async fn save_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(pool)
    .await?;
    Ok(())
}

/// Generic key-value read.
pub async fn load_setting(pool: &SqlitePool, key: &str) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?1")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.0))
}

/// Persist the full identity (viewer id+name and org id/name/urlKey) atomically,
/// so a partial failure can't leave a half-written identity.
pub async fn save_identity(
    pool: &SqlitePool,
    viewer_id: &str,
    viewer_name: &str,
    org_id: &str,
    org_name: &str,
    org_url_key: &str,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for (k, v) in [
        (VIEWER_NAME_KEY, viewer_name),
        (VIEWER_ID_KEY, viewer_id),
        (ORG_ID_KEY, org_id),
        (ORG_NAME_KEY, org_name),
        (ORG_URL_KEY_KEY, org_url_key),
    ] {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(k)
        .bind(v)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn load_org_id(pool: &SqlitePool) -> Result<Option<String>, sqlx::Error> {
    load_setting(pool, ORG_ID_KEY).await
}

/// (viewer_id, viewer_name) if both are cached.
pub async fn load_me(pool: &SqlitePool) -> Result<Option<(String, String)>, sqlx::Error> {
    let id = load_setting(pool, VIEWER_ID_KEY).await?;
    let name = load_viewer_name(pool).await?;
    Ok(match (id, name) {
        (Some(i), Some(n)) => Some((i, n)),
        _ => None,
    })
}

pub async fn load_viewer_name(pool: &SqlitePool) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?1")
        .bind(VIEWER_NAME_KEY)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn temp_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        // Nested path so init_pool's create_dir_all is actually exercised.
        let pool = init_pool(&dir.path().join("astryn/test.db")).await.unwrap();
        (dir, pool)
    }

    #[tokio::test]
    async fn migration_creates_settings_table() {
        let (_dir, pool) = temp_pool().await;
        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM settings")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count.0, 0);
    }

    #[tokio::test]
    async fn save_identity_sets_loadable_viewer_name() {
        let (_dir, pool) = temp_pool().await;
        assert_eq!(load_viewer_name(&pool).await.unwrap(), None);
        save_identity(&pool, "v1", "Abrar", "org1", "GAM", "gam")
            .await
            .unwrap();
        assert_eq!(
            load_viewer_name(&pool).await.unwrap(),
            Some("Abrar".to_string())
        );
        // upsert: saving new identity overwrites the name
        save_identity(&pool, "v1", "Abrar 2", "org1", "GAM", "gam")
            .await
            .unwrap();
        assert_eq!(
            load_viewer_name(&pool).await.unwrap(),
            Some("Abrar 2".to_string())
        );
    }

    #[tokio::test]
    async fn migration_creates_github_tables() {
        let (_dir, pool) = temp_pool().await;
        let prs: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM github_prs")
            .fetch_one(&pool)
            .await
            .unwrap();
        let meta: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM github_sync_meta")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((prs.0, meta.0), (0, 0));
    }

    #[tokio::test]
    async fn migration_creates_slack_tables() {
        let (_dir, pool) = temp_pool().await;
        for table in [
            "slack_conversations",
            "slack_messages",
            "slack_users",
            "slack_sync_meta",
        ] {
            let n: (i64,) = sqlx::query_as(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap_or_else(|e| panic!("table {table} missing: {e}"));
            assert_eq!(n.0, 0);
        }
    }

    #[tokio::test]
    async fn migration_creates_docs_tables() {
        let (_dir, pool) = temp_pool().await;
        for table in ["docs_files", "docs_sync_meta", "docs_sources"] {
            let n: (i64,) = sqlx::query_as(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap_or_else(|e| panic!("table {table} missing: {e}"));
            assert_eq!(n.0, 0);
        }
    }

    fn migration_files() -> (std::path::PathBuf, Vec<String>) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".sql"))
            .collect();
        names.sort();
        (dir, names)
    }

    async fn run_migration_file(pool: &SqlitePool, dir: &std::path::Path, name: &str) {
        let sql = std::fs::read_to_string(dir.join(name)).unwrap();
        sqlx::raw_sql(&sql)
            .execute(pool)
            .await
            .unwrap_or_else(|e| panic!("migration {name} failed: {e}"));
    }

    /// Apply migrations in order, stopping after the one prefixed `through`. Lets a
    /// test stand up an older schema and then step it forward one migration at a
    /// time, which `sqlx::migrate!` (all-or-nothing) can't express.
    async fn migrate_through(pool: &SqlitePool, through: &str) {
        let (dir, names) = migration_files();
        for name in names {
            run_migration_file(pool, &dir, &name).await;
            if name.starts_with(through) {
                return;
            }
        }
        panic!("no migration starting with {through}");
    }

    /// Apply every migration whose filename sorts before `prefix` (exclusive).
    async fn migrate_before(pool: &SqlitePool, prefix: &str) {
        let (dir, names) = migration_files();
        for name in names {
            if name.as_str() >= prefix {
                break;
            }
            run_migration_file(pool, &dir, &name).await;
        }
    }

    /// Apply exactly one migration, by filename prefix.
    async fn apply_migration(pool: &SqlitePool, prefix: &str) {
        let (dir, names) = migration_files();
        let name = names
            .iter()
            .find(|n| n.starts_with(prefix))
            .unwrap_or_else(|| panic!("no migration starting with {prefix}"));
        run_migration_file(pool, &dir, name).await;
    }

    /// Upgrading with a docs repo already configured must keep both the repo and
    /// its synced cache — a resync costs one API call per markdown file.
    #[tokio::test]
    async fn docs_sources_migration_carries_the_legacy_repo_forward() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("legacy.db"))
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();

        migrate_through(&pool, "0015").await;
        for (k, v) in [
            ("docs_repo_owner", "acme"),
            ("docs_repo_name", "core-docs"),
            ("docs_repo_branch", "release"),
        ] {
            save_setting(&pool, k, v).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO docs_files (path, name, kind, parent_path, sha, content, synced_at)
             VALUES ('README.md', 'README.md', 'blob', '', 'sha1', '# Hi', 'yesterday')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO docs_sync_meta (id, last_synced_at, file_count, tree_sha, truncated)
             VALUES (1, 'yesterday', 1, 'tree1', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();

        apply_migration(&pool, "0016").await;
        apply_migration(&pool, "0017").await;

        let sources: Vec<(String, String, Option<String>, i64, Option<String>)> = sqlx::query_as(
            "SELECT s.id, s.name, s.branch, COALESCE(m.file_count, 0), m.last_synced_at
             FROM docs_sources s
             LEFT JOIN docs_sync_meta m ON m.source_id = s.id
             ORDER BY s.position",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].0, "acme/core-docs@release");
        assert_eq!(sources[0].1, "core-docs"); // defaults to the repo name
        assert_eq!(sources[0].2.as_deref(), Some("release"));
        // The cache came along rather than being dropped.
        assert_eq!(sources[0].3, 1);
        assert_eq!(sources[0].4.as_deref(), Some("yesterday"));
        assert_eq!(
            docs::load_doc_content(&pool, &sources[0].0, "README.md")
                .await
                .unwrap()
                .as_deref(),
            Some("# Hi")
        );
        // The superseded settings keys are gone.
        assert_eq!(load_setting(&pool, "docs_repo_owner").await.unwrap(), None);
    }

    /// The same upgrade on a install that never configured a repo must leave an
    /// empty source list, not a half-built row from NULL settings.
    #[tokio::test]
    async fn docs_sources_migration_is_a_noop_without_a_legacy_repo() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("fresh.db"))
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();

        migrate_through(&pool, "0015").await;
        apply_migration(&pool, "0016").await;
        apply_migration(&pool, "0017").await;

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs_sources")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    /// 0017 adds source kinds: existing repositories become `github` sources with
    /// their cache intact, and a local folder row needs no owner/repo/branch.
    #[tokio::test]
    async fn source_kinds_migration_keeps_github_sources_and_allows_local_ones() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("kinds.db"))
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();

        migrate_through(&pool, "0016").await;
        sqlx::query(
            "INSERT INTO docs_sources (id, name, owner, repo, branch, position, created_at)
             VALUES ('acme/docs@main', 'Docs', 'acme', 'docs', 'main', 0, 'then')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO docs_files (source_id, path, name, kind, parent_path, sha, content, synced_at)
             VALUES ('acme/docs@main', 'README.md', 'README.md', 'blob', '', 's', '# Hi', 'then')",
        )
        .execute(&pool)
        .await
        .unwrap();

        apply_migration(&pool, "0017").await;

        let sources: Vec<(String, Option<String>, Option<String>)> =
            sqlx::query_as("SELECT kind, owner, location FROM docs_sources ORDER BY position")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].0, "github");
        assert_eq!(sources[0].1.as_deref(), Some("acme"));
        assert_eq!(sources[0].2, None);
        assert_eq!(
            docs::load_doc_content(&pool, "acme/docs@main", "README.md")
                .await
                .unwrap()
                .as_deref(),
            Some("# Hi")
        );

        sqlx::query(
            "INSERT INTO docs_sources (id, kind, name, location, position, created_at)
             VALUES ('local:/notes', 'local', 'Notes', '/notes', 1, 'now')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs_sources")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn google_accounts_migration_preserves_existing_install_under_default() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("legacy_google.db"))
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();

        migrate_before(&pool, "0080").await;

        // Seed realistic old single-account data.
        for (k, v) in [
            ("google_client_id", "123-abc.apps.googleusercontent.com"),
            ("google_email", "owner@corp.example"),
            (
                "google_scopes",
                "openid email https://www.googleapis.com/auth/gmail.readonly",
            ),
            ("gmail_history_id", "4242"),
            ("gmail_synced_at", "2026-12-29T10:00:00Z"),
            ("google_calendar_synced_at", "2026-12-29T10:05:00Z"),
            ("google_chat_user_id", "users/77"),
            ("google_chat_synced_at", "2026-12-29T10:06:00Z"),
            ("google_tasks_synced_at", "2026-12-29T10:07:00Z"),
        ] {
            save_setting(&pool, k, v).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO google_calendars (id, name, color, is_primary, access_role, selected, sync_token, full_synced_at)
             VALUES ('primary@corp.example', 'Work', '#112233', 1, 'owner', 1, 'ctok', '2026-12-28T00:00:00Z'),
                    ('holidays@group', 'Holidays', '#445566', 0, 'reader', 0, NULL, NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO google_events
               (calendar_id, id, title, description, location, html_link, meet_link, all_day,
                start_at, end_at, start_day, end_day, attendee_count)
             VALUES ('primary@corp.example', 'ev1', 'Standup', 'daily', 'Room 1',
                     'https://www.google.com/calendar/event?eid=1',
                     'https://meet.google.com/abc-defg-hij', 0,
                     '2026-12-30T04:00:00Z', '2026-12-30T04:30:00Z',
                     '2026-12-30', '2026-12-30', 3)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO gmail_messages
               (id, thread_id, from_name, from_addr, subject, snippet, date_ms, category, important, starred)
             VALUES ('m1', 't1', 'Ada', 'ada@x.example', 'Hello', 'snippet', 1700000000000, 'primary', 1, 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO docs_sources (id, kind, name, location, position, created_at)
             VALUES ('gdrive:folder/F1', 'gdrive', 'Handbook', 'folder/F1', 0, '2026-12-01T00:00:00Z')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO docs_files (source_id, path, name, kind, parent_path, sha, content, synced_at, position)
             VALUES ('gdrive:folder/F1', 'd1', 'Onboarding', 'blob', '', 't1', '# Welcome', '2026-12-29T00:00:00Z', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO google_drive_files (source_id, file_id, path, modified_time, version, web_view_link)
             VALUES ('gdrive:folder/F1', 'd1', 'd1', 't1', '1', 'https://docs.google.com/document/d/d1/edit')",
        )
        .execute(&pool)
        .await
        .unwrap();

        apply_migration(&pool, "0080").await;

        // Account `default` exists with email, scopes, and all five services.
        let accounts = google::list_accounts(&pool).await.unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "default");
        assert_eq!(accounts[0].email.as_deref(), Some("owner@corp.example"));
        assert_eq!(accounts[0].scopes.len(), 3);
        assert_eq!(accounts[0].services.len(), 5);

        // Old settings removed; client id preserved.
        assert_eq!(
            load_setting(&pool, "google_client_id")
                .await
                .unwrap()
                .as_deref(),
            Some("123-abc.apps.googleusercontent.com")
        );
        for removed in [
            "google_email",
            "google_scopes",
            "gmail_history_id",
            "gmail_synced_at",
            "google_calendar_synced_at",
            "google_chat_user_id",
            "google_chat_synced_at",
            "google_tasks_synced_at",
        ] {
            assert_eq!(
                load_setting(&pool, removed).await.unwrap(),
                None,
                "{removed}"
            );
        }

        // Sync state moved to google_account_sync under `default`.
        assert_eq!(
            google::load_sync_value(&pool, "default", gmail::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("4242")
        );
        assert_eq!(
            google::load_sync_value(&pool, "default", google::CALENDAR_SYNCED_AT_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("2026-12-29T10:05:00Z")
        );
        assert_eq!(
            google::load_sync_value(&pool, "default", google_chat::USER_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("users/77")
        );

        // Selected and unselected calendars preserved under `default`.
        let cals = google::list_calendars(&pool).await.unwrap();
        assert_eq!(cals.len(), 2);
        assert!(cals.iter().all(|c| c.account_id == "default"));
        let work = cals
            .iter()
            .find(|c| c.id == "primary@corp.example")
            .unwrap();
        let hol = cals.iter().find(|c| c.id == "holidays@group").unwrap();
        assert!(work.selected && work.is_primary);
        assert!(!hol.selected && !hol.is_primary);
        let sync_states = google::selected_sync_states(&pool, "default")
            .await
            .unwrap();
        assert_eq!(sync_states[0].sync_token.as_deref(), Some("ctok"));

        // Events preserved under `default` with authuser links.
        let events = google::list_events(&pool, "2026-12-30", "2026-12-31")
            .await
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].account_id, "default");
        assert_eq!(
            events[0].account_email.as_deref(),
            Some("owner@corp.example")
        );
        assert_eq!(events[0].title, "Standup");

        // Unread mail preserved under `default`.
        apply_migration(&pool, "0081").await;
        apply_migration(&pool, "0091").await;
        let mails = gmail::list_mails(&pool).await.unwrap();
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].account_id, "default");
        assert_eq!(mails[0].mail.id, "m1");
        assert_eq!(mails[0].mail.subject, "Hello");

        // Drive source and cached doc preserved under `default`.
        let sources = docs::list_docs_sources(&pool).await.unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id, "gdrive:folder/F1");
        assert_eq!(sources[0].account_id.as_deref(), Some("default"));
        assert_eq!(
            sources[0].account_email.as_deref(),
            Some("owner@corp.example")
        );
        assert_eq!(
            docs::load_doc_content(&pool, "gdrive:folder/F1", "d1")
                .await
                .unwrap()
                .as_deref(),
            Some("# Welcome")
        );
        assert_eq!(
            google_drive::load_web_link(&pool, "gdrive:folder/F1", "d1")
                .await
                .unwrap()
                .as_deref(),
            Some("https://docs.google.com/document/d/d1/edit?authuser=owner%40corp.example")
        );
    }

    #[tokio::test]
    async fn gmail_text_migration_keeps_cached_mail_and_forces_a_full_read() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("gmail_0080.db"))
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
        migrate_before(&pool, "0081").await;

        for (id, email) in [("a1", "one@corp.example"), ("a2", "two@corp.example")] {
            google::upsert_account(&pool, id, Some(email), &[], "t")
                .await
                .unwrap();
            for (key, value) in [
                (gmail::HISTORY_ID_KEY, "4242"),
                (gmail::SYNCED_AT_KEY, "2026-12-29T10:00:00Z"),
                (google::CALENDAR_SYNCED_AT_KEY, "2026-12-29T10:05:00Z"),
            ] {
                google::save_sync_value(&pool, id, key, value)
                    .await
                    .unwrap();
            }
            sqlx::query(
                "INSERT INTO gmail_messages
                   (account_id, id, thread_id, subject, snippet, date_ms, category)
                 VALUES (?1, 'm1', 't1', 'Hello', 'snippet', 1700000000000, 'primary')",
            )
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }

        apply_migration(&pool, "0081").await;
        // The reader also asks for the labels column added later.
        apply_migration(&pool, "0091").await;

        let mails = gmail::list_mails(&pool).await.unwrap();
        assert_eq!(mails.len(), 2);
        let thread = gmail::load_thread(&pool, "a1", "t1").await.unwrap();
        assert_eq!(thread.len(), 1);
        let m = &thread[0];
        assert!(m.unread && m.in_inbox && !m.sent && !m.list_mail);
        assert_eq!((m.to_addrs.as_str(), m.cc_addrs.as_str()), ("", ""));
        assert_eq!((&m.body_text, &m.rfc_message_id), (&None, &None));
        for id in ["a1", "a2"] {
            let value = |key: &'static str| google::load_sync_value(&pool, id, key);
            assert_eq!(value(gmail::HISTORY_ID_KEY).await.unwrap(), None);
            assert!(value(gmail::SYNCED_AT_KEY).await.unwrap().is_some());
            assert!(value(google::CALENDAR_SYNCED_AT_KEY)
                .await
                .unwrap()
                .is_some());
        }
    }

    #[tokio::test]
    async fn google_accounts_migration_is_clean_on_a_fresh_database() {
        let (_dir, pool) = temp_pool().await;
        assert!(google::list_accounts(&pool).await.unwrap().is_empty());
        assert!(google::list_calendars(&pool).await.unwrap().is_empty());
        assert!(gmail::list_mails(&pool).await.unwrap().is_empty());
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs_sources")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }

    #[tokio::test]
    async fn google_accounts_migration_is_a_noop_when_never_signed_in() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("unsigned.db"))
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();

        migrate_before(&pool, "0080").await;
        // Client ID saved, but never completed sign-in (no google_scopes).
        save_setting(
            &pool,
            "google_client_id",
            "123-abc.apps.googleusercontent.com",
        )
        .await
        .unwrap();

        apply_migration(&pool, "0080").await;

        assert!(google::list_accounts(&pool).await.unwrap().is_empty());
        assert_eq!(
            load_setting(&pool, "google_client_id")
                .await
                .unwrap()
                .as_deref(),
            Some("123-abc.apps.googleusercontent.com")
        );
    }

    #[tokio::test]
    async fn assistant_channels_migration_moves_old_messages_to_main_as_read() {
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("assistant_0084.db"))
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();

        migrate_before(&pool, "0085").await;
        sqlx::query(
            "INSERT INTO assistant_messages (role, content, created_at)
             VALUES ('user', 'old question', '2026-12-30T09:00:00Z'),
                    ('assistant', 'old answer', '2026-12-30T09:01:00Z')",
        )
        .execute(&pool)
        .await
        .unwrap();

        apply_migration(&pool, "0085").await;

        let channel_ids: Vec<i64> =
            sqlx::query_scalar("SELECT channel_id FROM assistant_messages ORDER BY id ASC")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(channel_ids, vec![1, 1]);

        let channels = crate::assistant::channels::list(&pool).await.unwrap();
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].id, crate::assistant::channels::MAIN_ID);
        assert_eq!(channels[0].name, "Main");
        assert!(!channels[0].unread);
        assert_eq!(channels[0].last_message.as_deref(), Some("old answer"));
        assert_eq!(channels[0].last_role.as_deref(), Some("assistant"));

        crate::assistant::store::add_message(
            &pool,
            crate::assistant::channels::MAIN_ID,
            "assistant",
            "new answer",
            "2026-12-30T09:02:00Z",
        )
        .await
        .unwrap();
        let channels = crate::assistant::channels::list(&pool).await.unwrap();
        assert!(channels[0].unread);
    }
}
