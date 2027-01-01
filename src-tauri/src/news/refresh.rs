//! Feed fetching and refresh orchestration.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures_util::stream::{self, StreamExt};
use serde::Serialize;
use sqlx::SqlitePool;
use tauri::{AppHandle, Emitter, Manager};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use super::outlets::{self, Feed};
use super::store::{self, NewArticle};
use super::{feed, group, image};
use crate::commands::{AppState, CmdError};
use crate::doc_search::embedder::{Embedder, MODEL_NAME};
use crate::doc_search::engine::Engine;
use crate::modules::ModuleId;

pub const CHANGED_EVENT: &str = "news-changed";
pub const ALREADY_REFRESHING_MSG: &str = "News is already refreshing.";

const MAX_CONCURRENCY: usize = 6;
const EMBED_BATCH: usize = 16;
const MAX_SUMMARY_EMBED_CHARS: usize = 250;
const MAX_FEED_BYTES: usize = 6 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const START_DELAY: Duration = Duration::from_secs(20);
const CHECK_INTERVAL: Duration = Duration::from_secs(60);
const REFRESH_EVERY: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub new_articles: usize,
    pub failed: Vec<String>,
    pub at: String,
}

#[derive(Default)]
pub struct NewsState {
    pub lock: tokio::sync::Mutex<()>,
    pub last: std::sync::Mutex<Option<Report>>,
    pub last_attempt: std::sync::Mutex<Option<Instant>>,
}

pub fn should_refresh(active: bool, last_attempt: Option<Instant>, now: Instant) -> bool {
    active && last_attempt.is_none_or(|t| now.saturating_duration_since(t) >= REFRESH_EVERY)
}

pub fn embed_text(title: &str, summary: &str) -> String {
    let s = summary.trim();
    if s.is_empty() {
        title.to_string()
    } else {
        let short = feed::truncate_chars(s, MAX_SUMMARY_EMBED_CHARS);
        format!("{title}. {short}")
    }
}

fn http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let policy = reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() > MAX_REDIRECTS {
                    attempt.error("too many redirects")
                } else if attempt.url().scheme() != "https" {
                    attempt.error("non-https redirect blocked")
                } else {
                    attempt.follow()
                }
            });
            reqwest::Client::builder()
                .user_agent(concat!(
                    "Astryn/",
                    env!("CARGO_PKG_VERSION"),
                    " feed reader"
                ))
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .redirect(policy)
                .build()
                .map_err(|_| "Could not build HTTP client.".to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub async fn fetch_feed(url: &str) -> Result<Vec<u8>, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "Invalid feed URL.".to_string())?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return Err("Feed URL must use https.".to_string());
    }

    let mut resp = http_client()?
        .get(parsed)
        .send()
        .await
        .map_err(|_| "Could not fetch feed.".to_string())?;
    if !resp.status().is_success() {
        return Err("Feed request failed.".to_string());
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_FEED_BYTES as u64)
    {
        return Err("Feed response was too large.".to_string());
    }

    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "Could not read feed response.".to_string())?
    {
        if buf.len() + chunk.len() > MAX_FEED_BYTES {
            return Err("Feed response was too large.".to_string());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn embed_and_group(
    pool: &SqlitePool,
    embedder: Arc<dyn Embedder>,
    now: OffsetDateTime,
) -> Result<(), String> {
    let pending = store::pending_embeddings(pool, MODEL_NAME, now)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let mut work: Vec<(i64, String)> = pending
        .into_iter()
        .map(|p| (p.id, embed_text(&p.title, &p.summary)))
        .collect();
    work.sort_by(|a, b| a.1.len().cmp(&b.1.len()).then_with(|| a.0.cmp(&b.0)));

    for chunk in work.chunks(EMBED_BATCH) {
        let ids: Vec<i64> = chunk.iter().map(|(id, _)| *id).collect();
        let texts: Vec<String> = chunk.iter().map(|(_, text)| text.clone()).collect();
        let e = embedder.clone();
        let vectors = tokio::task::spawn_blocking(move || e.embed(&texts))
            .await
            .map_err(|_| "Internal error.".to_string())??;
        let updates: Vec<(i64, Vec<f32>)> = ids.into_iter().zip(vectors).collect();
        store::set_embeddings(pool, &updates, MODEL_NAME)
            .await
            .map_err(|_| "Internal error.".to_string())?;
    }

    let recent_docs = store::recent_docs(pool, now)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    if !recent_docs.is_empty() {
        let grouped_article_ids = tokio::task::spawn_blocking(move || {
            let doc_texts: Vec<String> = recent_docs
                .iter()
                .map(|d| embed_text(&d.title, &d.summary))
                .collect();
            let docs: Vec<group::Doc<'_>> = recent_docs
                .iter()
                .zip(&doc_texts)
                .map(|(d, text)| group::Doc {
                    text,
                    vector: &d.vector,
                    story: Some(d.story_id),
                })
                .collect();
            group::group(&docs)
                .into_iter()
                .filter(|c| c.len() > 1)
                .map(|c| {
                    c.into_iter()
                        .map(|idx| recent_docs[idx].id)
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|_| "Internal error.".to_string())?;

        store::apply_groups(pool, &grouped_article_ids)
            .await
            .map_err(|_| "Internal error.".to_string())?;
    }
    Ok(())
}

pub async fn refresh_with<F, Fut>(
    pool: &SqlitePool,
    embedder: Option<Arc<dyn Embedder>>,
    now: OffsetDateTime,
    fetch: F,
) -> Result<Report, String>
where
    F: Fn(&'static str) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, String>>,
{
    refresh_with_guard(pool, embedder, now, || true, fetch).await
}

async fn refresh_with_guard<F, Fut, G>(
    pool: &SqlitePool,
    embedder: Option<Arc<dyn Embedder>>,
    now: OffsetDateTime,
    still_on: G,
    fetch: F,
) -> Result<Report, String>
where
    F: Fn(&'static str) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, String>>,
    G: Fn() -> bool,
{
    // Built up front: a closure inside the stream makes this future not `Send`.
    let requests: Vec<_> = outlets::FEEDS
        .iter()
        .enumerate()
        .map(|(idx, f)| {
            let fut = fetch(f.url);
            async move { (idx, f, fut.await) }
        })
        .collect();
    let mut fetched: Vec<(usize, &'static Feed, Result<Vec<u8>, String>)> = stream::iter(requests)
        .buffer_unordered(MAX_CONCURRENCY)
        .collect()
        .await;
    fetched.sort_by_key(|(idx, _, _)| *idx);

    let mut failed_feeds = 0usize;
    let mut failed_outlets: BTreeSet<&'static str> = BTreeSet::new();
    let mut parsed_articles: Vec<NewArticle> = Vec::new();

    for (_, f, result) in fetched {
        match result {
            Ok(xml) => {
                if let Some(outlet) = outlets::outlet(f.outlet) {
                    let items = tokio::task::spawn_blocking(move || feed::parse(&xml, outlet, now))
                        .await
                        .unwrap_or_default();
                    for item in items {
                        parsed_articles.push(NewArticle {
                            outlet: f.outlet.to_string(),
                            topic: f.topic,
                            title: item.title,
                            summary: item.summary,
                            url: item.url,
                            image_url: item.image_url,
                            published_ms: store::ms(item.published),
                        });
                    }
                }
            }
            Err(_) => {
                failed_feeds += 1;
                failed_outlets.insert(f.outlet);
            }
        }
    }

    if failed_feeds == outlets::FEEDS.len() {
        return Err("Could not reach any news source.".to_string());
    }
    if !still_on() {
        return Err(CmdError::ModuleDisabled.to_string());
    }

    let new_articles = store::insert_articles(pool, &parsed_articles, now)
        .await
        .map_err(|_| "Internal error.".to_string())?;

    if let Some(embedder) = embedder {
        if still_on() {
            // If embedding fails, keep the articles ungrouped and continue so pruning still runs.
            let _ = embed_and_group(pool, embedder, now).await;
        }
    }

    if !still_on() {
        return Err(CmdError::ModuleDisabled.to_string());
    }

    store::prune(pool, now)
        .await
        .map_err(|_| "Internal error.".to_string())?;

    Ok(Report {
        new_articles,
        failed: failed_outlets.into_iter().map(String::from).collect(),
        at: now.format(&Rfc3339).unwrap_or_default(),
    })
}

/// Refresh every news feed now, group stories if the local embedding model is
/// present (regardless of the docs search switch), clean orphaned images, and
/// notify listeners.
pub async fn refresh_now(app: &AppHandle) -> Result<Report, String> {
    let state = app.state::<AppState>();
    state.require(ModuleId::News).map_err(|e| e.to_string())?;
    let Ok(_guard) = state.news.lock.try_lock() else {
        return Err(ALREADY_REFRESHING_MSG.to_string());
    };
    if !state.module_active(ModuleId::News) {
        return Err(CmdError::ModuleDisabled.to_string());
    }
    *state
        .news
        .last_attempt
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());

    let engine = app.state::<Arc<Engine>>();
    let embedder = if engine.model_present() {
        engine.embedder_unchecked().await.ok()
    } else {
        None
    };

    let now = OffsetDateTime::now_utc();
    let report = refresh_with_guard(
        &state.pool,
        embedder,
        now,
        || state.module_active(ModuleId::News),
        |url| fetch_feed(url),
    )
    .await?;

    if let Ok(data_dir) = app.path().app_data_dir() {
        image::clean(&data_dir, &state.pool).await;
    }

    *state.news.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
    let _ = app.emit(CHANGED_EVENT, ());
    Ok(report)
}

/// Background refresh loop: first check 20 s after start, then every 60 s.
/// Refreshes when News is active and at least 30 minutes passed since the last attempt.
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let first = tokio::time::Instant::now() + START_DELAY;
        let mut interval = tokio::time::interval_at(first, CHECK_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let state = app.state::<AppState>();
            let active = state.module_active(ModuleId::News);
            let last = *state
                .news
                .last_attempt
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if should_refresh(active, last, Instant::now()) {
                let _ = refresh_now(&app).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc_search::engine::tests::TopicEmbedder;
    use time::macros::datetime;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn now() -> OffsetDateTime {
        datetime!(2027-01-01 00:00:00 UTC)
    }

    fn rss_item(title: &str, url: &str) -> Vec<u8> {
        format!(
            r#"<rss version="2.0"><channel><item>
            <title>{title}</title>
            <link>{url}</link>
            <description>{title} details</description>
            <pubDate>Thu, 31 Dec 2026 22:00:00 UTC</pubDate>
            </item></channel></rss>"#
        )
        .into_bytes()
    }

    #[tokio::test]
    async fn refresh_groups_matching_event_dedups_second_run_and_reports_failure() {
        let (_d, pool) = pool().await;
        let embedder: Arc<dyn Embedder> = Arc::new(TopicEmbedder);
        let bbc_world = "https://feeds.bbci.co.uk/news/world/rss.xml";
        let guardian_world = "https://www.theguardian.com/world/rss";
        let npr_world = "https://feeds.npr.org/1004/rss.xml";
        let failing_url = "https://www.ft.com/rss/home";

        let fake_fetch = |url: &'static str| async move {
            match url {
                u if u == bbc_world => Ok(rss_item("Annual holiday travel surge", "https://bbc/1")),
                u if u == guardian_world => Ok(rss_item(
                    "Workers take time away for holiday",
                    "https://g/1",
                )),
                u if u == npr_world => Ok(rss_item("Election debate tonight", "https://npr/1")),
                u if u == failing_url => Err("boom".to_string()),
                _ => Ok(b"<rss version=\"2.0\"><channel/></rss>".to_vec()),
            }
        };

        let first = refresh_with(&pool, Some(embedder.clone()), now(), fake_fetch)
            .await
            .unwrap();
        assert_eq!(first.new_articles, 3);
        assert_eq!(first.failed, vec!["ft".to_string()]);

        let stories = store::list(&pool, None, false, 0, 10, now()).await.unwrap();
        assert_eq!(stories.len(), 2);
        let grouped = stories.iter().find(|s| s.outlets.len() == 2).unwrap();
        assert_eq!(grouped.articles.len(), 2);

        let second = refresh_with(&pool, Some(embedder), now(), fake_fetch)
            .await
            .unwrap();
        assert_eq!(second.new_articles, 0);
        assert_eq!(second.failed, vec!["ft".to_string()]);
    }

    #[tokio::test]
    async fn refresh_works_without_embedder_and_errors_when_all_feeds_fail() {
        let (_d, pool) = pool().await;
        let bbc_world = "https://feeds.bbci.co.uk/news/world/rss.xml";
        let guardian_world = "https://www.theguardian.com/world/rss";

        let report = refresh_with(&pool, None, now(), |url| async move {
            match url {
                u if u == bbc_world => Ok(rss_item("Annual holiday travel surge", "https://bbc/1")),
                u if u == guardian_world => Ok(rss_item(
                    "Workers take time away for holiday",
                    "https://g/1",
                )),
                _ => Ok(b"<rss version=\"2.0\"><channel/></rss>".to_vec()),
            }
        })
        .await
        .unwrap();
        assert_eq!(report.new_articles, 2);
        // Without an embedder, articles stay ungrouped.
        let stories = store::list(&pool, None, false, 0, 10, now()).await.unwrap();
        assert_eq!(stories.len(), 2);

        let err = refresh_with(&pool, None, now(), |_| async { Err("offline".to_string()) })
            .await
            .unwrap_err();
        assert_eq!(err, "Could not reach any news source.");
    }

    #[tokio::test]
    async fn failing_embedder_keeps_articles_ungrouped_and_still_prunes() {
        struct BrokenEmbedder;
        impl Embedder for BrokenEmbedder {
            fn embed(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
                Err("embedding failed".to_string())
            }
        }

        let (_d, pool) = pool().await;
        let old = now() - time::Duration::days(8);
        store::insert_articles(
            &pool,
            &[NewArticle {
                outlet: "bbc".into(),
                topic: outlets::Topic::World,
                title: "Stale".into(),
                summary: String::new(),
                url: "https://bbc/old".into(),
                image_url: None,
                published_ms: store::ms(old),
            }],
            now(),
        )
        .await
        .unwrap();

        let bbc_world = "https://feeds.bbci.co.uk/news/world/rss.xml";
        let guardian_world = "https://www.theguardian.com/world/rss";
        let report = refresh_with(
            &pool,
            Some(Arc::new(BrokenEmbedder)),
            now(),
            |url| async move {
                match url {
                    u if u == bbc_world => {
                        Ok(rss_item("Annual holiday travel surge", "https://bbc/1"))
                    }
                    u if u == guardian_world => Ok(rss_item(
                        "Workers take time away for holiday",
                        "https://g/1",
                    )),
                    _ => Ok(b"<rss version=\"2.0\"><channel/></rss>".to_vec()),
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(report.new_articles, 2);
        let stories = store::list(&pool, None, false, 0, 10, now()).await.unwrap();
        assert_eq!(stories.len(), 2);
        let total_articles: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM news_articles")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(total_articles, 2);
    }

    #[test]
    fn should_refresh_respects_active_flag_and_interval() {
        let t0 = Instant::now();
        assert!(!should_refresh(false, None, t0));
        assert!(should_refresh(true, None, t0));
        assert!(!should_refresh(
            true,
            Some(t0),
            t0 + Duration::from_secs(29 * 60 + 59)
        ));
        assert!(should_refresh(
            true,
            Some(t0),
            t0 + Duration::from_secs(30 * 60)
        ));
    }

    /// Reads the real feeds with the real model. Run it alone, in release:
    /// `cargo test --release --lib live_feeds -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_feeds_parse_and_group() {
        use crate::doc_search::embedder::{BgeEmbedder, MODEL_DIR};
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("models")
            .join(MODEL_DIR);
        let embedder: Arc<dyn Embedder> = Arc::new(BgeEmbedder::load(&dir).unwrap());
        let (_d, pool) = pool().await;
        let now = OffsetDateTime::now_utc();
        let started = std::time::Instant::now();
        let report = refresh_with(&pool, Some(embedder), now, |url| fetch_feed(url))
            .await
            .unwrap();
        println!("{report:?} in {:?}", started.elapsed());
        let per_outlet: Vec<(String, i64, i64, i64)> = sqlx::query_as(
            "SELECT outlet, COUNT(*), COUNT(image_url), SUM(summary != '')
             FROM news_articles GROUP BY outlet ORDER BY outlet",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        println!("outlet, articles, images, summaries: {per_outlet:#?}");
        let stories = store::list(&pool, None, false, 0, 5_000, now)
            .await
            .unwrap();
        let shared = stories.iter().filter(|s| s.outlets.len() > 1).count();
        println!("{} stories, {shared} from 2+ outlets", stories.len());
        for s in stories.iter().take(25) {
            println!("[{:?}] {} {:?}", s.topic, s.title, s.outlets);
        }
        assert!(report.failed.is_empty(), "failed: {:?}", report.failed);
        assert_eq!(per_outlet.len(), outlets::OUTLETS.len());
        assert!(shared > 10);
    }
}
