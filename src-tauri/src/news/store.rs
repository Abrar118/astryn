//! SQLite storage for news stories and articles.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use sqlx::SqlitePool;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

use super::classify;
use super::group;
use super::outlets::{self, Topic};
use crate::doc_search::embedder::{from_blob, to_blob, MODEL_NAME};

#[derive(Debug, Clone)]
pub struct NewArticle {
    pub outlet: String,
    pub topic: Topic,
    pub title: String,
    pub summary: String,
    pub url: String,
    pub image_url: Option<String>,
    pub published_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArticleRow {
    pub id: i64,
    pub story_id: i64,
    pub outlet: String,
    pub topic: Topic,
    pub title: String,
    pub summary: String,
    pub url: String,
    pub image_url: Option<String>,
    pub published_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Story {
    pub id: i64,
    pub title: String,
    pub topic: Topic,
    pub topics: Vec<Topic>,
    pub outlets: Vec<String>,
    pub articles: Vec<ArticleRow>,
    pub image_article: Option<i64>,
    pub published_ms: i64,
    pub saved: bool,
    pub summary: Option<String>,
    pub summary_current: bool,
}

#[derive(Debug, Clone)]
pub struct StoredDoc {
    pub id: i64,
    pub story_id: i64,
    pub title: String,
    pub summary: String,
    pub vector: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct PendingEmbed {
    pub id: i64,
    pub title: String,
    pub summary: String,
}

#[derive(sqlx::FromRow)]
struct RawStoryRow {
    id: i64,
    saved: bool,
    summary: Option<String>,
    summary_key: Option<String>,
}

#[derive(sqlx::FromRow)]
struct RawArticleRow {
    id: i64,
    story_id: i64,
    outlet: String,
    topic: String,
    title: String,
    summary: String,
    url: String,
    image_url: Option<String>,
    published_ms: i64,
}

impl RawArticleRow {
    fn into_article(self) -> Option<ArticleRow> {
        let topic = Topic::parse(&self.topic)?;
        Some(ArticleRow {
            id: self.id,
            story_id: self.story_id,
            outlet: self.outlet,
            topic,
            title: self.title,
            summary: self.summary,
            url: self.url,
            image_url: self.image_url,
            published_ms: self.published_ms,
        })
    }
}

pub(crate) fn ms(t: OffsetDateTime) -> i64 {
    (t.unix_timestamp_nanos() / 1_000_000) as i64
}

/// Deterministic key for the exact set of article ids in a story.
pub fn story_key(article_ids: &[i64]) -> String {
    let mut ids = article_ids.to_vec();
    ids.sort_unstable();
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// Insert new articles, each into its own new story. Skips known URLs (without
/// leaving empty stories behind) and skips articles whose outlet already has
/// the same lowercase title in the last 72 hours. Returns the count inserted.
pub async fn insert_articles(
    pool: &SqlitePool,
    articles: &[NewArticle],
    now: OffsetDateTime,
) -> Result<usize, sqlx::Error> {
    if articles.is_empty() {
        return Ok(0);
    }
    let cutoff_ms = ms(now - Duration::hours(group::WINDOW_HOURS));
    let created_at = now.format(&Rfc3339).unwrap_or_default();
    let mut tx = pool.begin().await?;
    let mut inserted = 0usize;

    for a in articles {
        let exists: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM news_articles WHERE url = ?1")
            .bind(&a.url)
            .fetch_optional(&mut *tx)
            .await?;
        if exists.is_some() {
            continue;
        }
        let dup_title: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM news_articles
             WHERE outlet = ?1 AND lower(title) = lower(?2) AND published_ms >= ?3
             LIMIT 1",
        )
        .bind(&a.outlet)
        .bind(&a.title)
        .bind(cutoff_ms)
        .fetch_optional(&mut *tx)
        .await?;
        if dup_title.is_some() {
            continue;
        }
        let story_res = sqlx::query("INSERT INTO news_stories (created_at) VALUES (?1)")
            .bind(&created_at)
            .execute(&mut *tx)
            .await?;
        let story_id = story_res.last_insert_rowid();
        let res = sqlx::query(
            "INSERT OR IGNORE INTO news_articles
               (story_id, outlet, topic, title, summary, url, image_url, published_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(story_id)
        .bind(&a.outlet)
        .bind(a.topic.as_str())
        .bind(&a.title)
        .bind(&a.summary)
        .bind(&a.url)
        .bind(&a.image_url)
        .bind(a.published_ms)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            sqlx::query("DELETE FROM news_stories WHERE id = ?1")
                .bind(story_id)
                .execute(&mut *tx)
                .await?;
            continue;
        }
        inserted += 1;
    }

    tx.commit().await?;
    Ok(inserted)
}

/// Articles still inside the grouping window without an embedding for
/// `model_name`, ordered by id.
pub async fn pending_embeddings(
    pool: &SqlitePool,
    model_name: &str,
    now: OffsetDateTime,
) -> Result<Vec<PendingEmbed>, sqlx::Error> {
    let mut rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, title, summary FROM news_articles
         WHERE (embedding IS NULL OR embedding_model IS NOT ?1) AND published_ms >= ?2
         ORDER BY published_ms DESC, id
         LIMIT ?3",
    )
    .bind(model_name)
    .bind(ms(now - Duration::hours(group::WINDOW_HOURS)))
    .bind(group::MAX_DOCS as i64)
    .fetch_all(pool)
    .await?;
    rows.sort_by_key(|r| r.0);
    Ok(rows
        .into_iter()
        .map(|(id, title, summary)| PendingEmbed { id, title, summary })
        .collect())
}

/// Articles from the last 72 hours that have an embedding for the current model.
pub async fn recent_docs(
    pool: &SqlitePool,
    now: OffsetDateTime,
) -> Result<Vec<StoredDoc>, sqlx::Error> {
    let cutoff_ms = ms(now - Duration::hours(group::WINDOW_HOURS));
    let rows: Vec<(i64, i64, String, String, Vec<u8>)> = sqlx::query_as(
        "SELECT id, story_id, title, summary, embedding
         FROM news_articles
         WHERE published_ms >= ?1 AND embedding IS NOT NULL AND embedding_model = ?2
         ORDER BY published_ms DESC, id ASC
         LIMIT ?3",
    )
    .bind(cutoff_ms)
    .bind(MODEL_NAME)
    .bind(group::MAX_DOCS as i64)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, story_id, title, summary, blob)| StoredDoc {
            id,
            story_id,
            title,
            summary,
            vector: from_blob(&blob),
        })
        .collect())
}

/// Store embedding vectors for articles in one transaction.
pub async fn set_embeddings(
    pool: &SqlitePool,
    items: &[(i64, Vec<f32>)],
    model_name: &str,
) -> Result<(), sqlx::Error> {
    if items.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for (id, vec) in items {
        sqlx::query("UPDATE news_articles SET embedding = ?1, embedding_model = ?2 WHERE id = ?3")
            .bind(to_blob(vec))
            .bind(model_name)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Merge stories for each group of article ids in one transaction. Keeps the
/// lowest story id, moves every article of the others into it, ORs `saved`,
/// clears the now outdated summary, and deletes the emptied stories.
pub async fn apply_groups(pool: &SqlitePool, groups: &[Vec<i64>]) -> Result<(), sqlx::Error> {
    if groups.is_empty() {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    for article_ids in groups {
        if article_ids.is_empty() {
            continue;
        }
        let ids_json = serde_json::to_string(article_ids).unwrap_or_else(|_| "[]".to_string());
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT id, story_id FROM news_articles
             WHERE id IN (SELECT value FROM json_each(?1))",
        )
        .bind(&ids_json)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            continue;
        }
        let mut story_ids: Vec<i64> = rows.iter().map(|r| r.1).collect();
        story_ids.sort_unstable();
        story_ids.dedup();
        if story_ids.len() <= 1 {
            continue;
        }
        let keep_story = story_ids[0];
        let old_stories = &story_ids[1..];
        let all_stories_json =
            serde_json::to_string(&story_ids).unwrap_or_else(|_| "[]".to_string());
        let old_stories_json =
            serde_json::to_string(old_stories).unwrap_or_else(|_| "[]".to_string());

        let any_saved: bool = sqlx::query_scalar(
            "SELECT EXISTS(
               SELECT 1 FROM news_stories
               WHERE id IN (SELECT value FROM json_each(?1)) AND saved != 0
             )",
        )
        .bind(&all_stories_json)
        .fetch_one(&mut *tx)
        .await?;

        // Whole stories move, so articles too old to be in the group come along.
        sqlx::query(
            "UPDATE news_articles SET story_id = ?1
             WHERE story_id IN (SELECT value FROM json_each(?2))",
        )
        .bind(keep_story)
        .bind(&old_stories_json)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE news_stories SET saved = ?1, summary = NULL, summary_key = NULL WHERE id = ?2",
        )
        .bind(any_saved)
        .bind(keep_story)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM news_stories WHERE id IN (SELECT value FROM json_each(?1))")
            .bind(&old_stories_json)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Delete articles older than 7 days unless their story is saved, and delete
/// any story left without articles.
pub async fn prune(pool: &SqlitePool, now: OffsetDateTime) -> Result<usize, sqlx::Error> {
    let cutoff_ms = ms(now - Duration::days(7));
    let mut tx = pool.begin().await?;
    let deleted = sqlx::query(
        "DELETE FROM news_articles
         WHERE published_ms < ?1
           AND story_id NOT IN (SELECT id FROM news_stories WHERE saved != 0)",
    )
    .bind(cutoff_ms)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query(
        "DELETE FROM news_stories
         WHERE NOT EXISTS (SELECT 1 FROM news_articles WHERE story_id = news_stories.id)",
    )
    .execute(&mut *tx)
    .await?;
    // Vectors are only used inside the grouping window; keep the database small.
    sqlx::query(
        "UPDATE news_articles SET embedding = NULL, embedding_model = NULL
         WHERE embedding IS NOT NULL AND published_ms < ?1",
    )
    .bind(ms(now - Duration::hours(group::WINDOW_HOURS)))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(deleted as usize)
}

fn build_story(row: RawStoryRow, mut articles: Vec<ArticleRow>) -> Option<Story> {
    articles.retain(|a| !classify::is_advert(&a.title, &a.url));
    if articles.is_empty() {
        return None;
    }
    articles.sort_by(|a, b| {
        b.published_ms
            .cmp(&a.published_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    let published_ms = articles[0].published_ms;
    let is_via_google = |id: &str| outlets::outlet(id).is_some_and(|o| o.via_google);

    let title = articles
        .iter()
        .find(|a| !is_via_google(&a.outlet) && !a.summary.trim().is_empty())
        .unwrap_or(&articles[0])
        .title
        .clone();

    let parts: Vec<_> = articles
        .iter()
        .map(|a| (a.topic, a.outlet.as_str(), a.url.as_str(), a.title.as_str()))
        .collect();
    let (topic, topics) = classify::story_topics(&parts);

    let mut seen_outlets = HashSet::new();
    let mut outlet_ids = Vec::new();
    for a in &articles {
        if seen_outlets.insert(a.outlet.as_str()) {
            outlet_ids.push(a.outlet.clone());
        }
    }

    let image_article = articles
        .iter()
        .find(|a| a.image_url.is_some())
        .or_else(|| articles.iter().find(|a| !is_via_google(&a.outlet)))
        .map(|a| a.id);

    let ids: Vec<i64> = articles.iter().map(|a| a.id).collect();
    let key = story_key(&ids);
    let summary_current = row.summary.is_some() && row.summary_key.as_deref() == Some(key.as_str());

    Some(Story {
        id: row.id,
        title,
        topic,
        topics,
        outlets: outlet_ids,
        articles,
        image_article,
        published_ms,
        saved: row.saved,
        summary: row.summary,
        summary_current,
    })
}

/// The unfiltered list is mostly tech and research: two of those for each other
/// story, both kept in their own order.
fn favour_tech(stories: Vec<Story>) -> Vec<Story> {
    let total = stories.len();
    let (tech, other): (Vec<_>, Vec<_>) = stories.into_iter().partition(|s| {
        matches!(
            s.topic,
            Topic::Ai
                | Topic::Llm
                | Topic::Hardware
                | Topic::Quantum
                | Topic::Research
                | Topic::Technology
        )
    });
    let (mut tech, mut other) = (tech.into_iter(), other.into_iter());
    let mut out = Vec::with_capacity(total);
    while out.len() < total {
        out.extend(tech.by_ref().take(2));
        out.extend(other.next());
    }
    out
}

async fn load_stories_by_ids(pool: &SqlitePool, ids: &[i64]) -> Result<Vec<Story>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_string());
    let story_rows: Vec<RawStoryRow> = sqlx::query_as(
        "SELECT id, saved, summary, summary_key FROM news_stories
         WHERE id IN (SELECT value FROM json_each(?1))",
    )
    .bind(&json)
    .fetch_all(pool)
    .await?;
    let article_rows: Vec<RawArticleRow> = sqlx::query_as(
        "SELECT id, story_id, outlet, topic, title, summary, url, image_url, published_ms
         FROM news_articles
         WHERE story_id IN (SELECT value FROM json_each(?1))",
    )
    .bind(&json)
    .fetch_all(pool)
    .await?;
    let mut by_story: HashMap<i64, Vec<ArticleRow>> = HashMap::new();
    for raw in article_rows {
        if let Some(a) = raw.into_article() {
            by_story.entry(a.story_id).or_default().push(a);
        }
    }
    Ok(story_rows
        .into_iter()
        .filter_map(|s| {
            let articles = by_story.remove(&s.id).unwrap_or_default();
            build_story(s, articles)
        })
        .collect())
}

/// Ranked stories from the last 7 days (or all saved stories when `saved_only`).
pub async fn list(
    pool: &SqlitePool,
    topic: Option<Topic>,
    saved_only: bool,
    offset: usize,
    limit: usize,
    now: OffsetDateTime,
) -> Result<Vec<Story>, sqlx::Error> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let now_ms = ms(now);
    let ids: Vec<i64> = if saved_only {
        sqlx::query_scalar("SELECT id FROM news_stories WHERE saved != 0")
            .fetch_all(pool)
            .await?
    } else {
        let cutoff_ms = ms(now - Duration::days(7));
        sqlx::query_scalar("SELECT DISTINCT story_id FROM news_articles WHERE published_ms >= ?1")
            .bind(cutoff_ms)
            .fetch_all(pool)
            .await?
    };

    let mut stories = load_stories_by_ids(pool, &ids).await?;
    if let Some(t) = topic {
        // The tag shown on the story, so a filter never lists differently tagged ones.
        stories.retain(|s| s.topic == t);
    }
    let rank = |s: &Story| -> f64 {
        let age_hours = ((now_ms - s.published_ms) as f64) / 3_600_000.0;
        let boost = 6.0 * (s.outlets.len().saturating_sub(1).min(5) as f64);
        age_hours - boost
    };
    stories.sort_by(|a, b| rank(a).total_cmp(&rank(b)).then_with(|| b.id.cmp(&a.id)));
    if topic.is_none() && !saved_only {
        stories = favour_tech(stories);
    }
    Ok(stories.into_iter().skip(offset).take(limit).collect())
}

pub async fn get(pool: &SqlitePool, id: i64) -> Result<Option<Story>, sqlx::Error> {
    Ok(load_stories_by_ids(pool, &[id]).await?.into_iter().next())
}

pub async fn set_saved(pool: &SqlitePool, id: i64, saved: bool) -> Result<bool, sqlx::Error> {
    let res = sqlx::query("UPDATE news_stories SET saved = ?1 WHERE id = ?2")
        .bind(saved)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Store a neutral summary and its key only if the story still has the exact
/// same set of article ids (single conditional UPDATE inside a transaction).
pub async fn save_summary(
    pool: &SqlitePool,
    story_id: i64,
    expected_ids: &[i64],
    summary_json: &str,
) -> Result<bool, sqlx::Error> {
    let mut expected = expected_ids.to_vec();
    expected.sort_unstable();
    expected.dedup();
    if expected.is_empty() {
        return Ok(false);
    }
    let key = story_key(&expected);
    let expected_json = serde_json::to_string(&expected).unwrap_or_else(|_| "[]".to_string());
    let mut tx = pool.begin().await?;
    let res = sqlx::query(
        "UPDATE news_stories
         SET summary = ?1, summary_key = ?2
         WHERE id = ?3
           AND (SELECT COUNT(*) FROM news_articles WHERE story_id = ?3) = ?4
           AND NOT EXISTS (
             SELECT 1 FROM news_articles
             WHERE story_id = ?3 AND id NOT IN (SELECT value FROM json_each(?5))
           )",
    )
    .bind(summary_json)
    .bind(&key)
    .bind(story_id)
    .bind(expected.len() as i64)
    .bind(&expected_json)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

fn like_pattern(word: &str) -> String {
    let mut out = String::with_capacity(word.len() + 2);
    out.push('%');
    for c in word.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Stories with an article whose title or summary contains every word.
pub async fn search(
    pool: &SqlitePool,
    words: &[impl AsRef<str>],
    limit: usize,
) -> Result<Vec<Story>, sqlx::Error> {
    let patterns: Vec<String> = words
        .iter()
        .map(|w| w.as_ref().trim())
        .filter(|w| !w.is_empty())
        .map(like_pattern)
        .collect();
    if patterns.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let clauses = (0..patterns.len())
        .map(|i| {
            let p = i + 1;
            format!("(title LIKE ?{p} ESCAPE '\\' OR summary LIKE ?{p} ESCAPE '\\')")
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    let limit_param = patterns.len() + 1;
    let sql = format!(
        "SELECT story_id
         FROM news_articles
         WHERE {clauses}
         GROUP BY story_id
         ORDER BY MAX(published_ms) DESC, story_id DESC
         LIMIT ?{limit_param}"
    );
    let mut q = sqlx::query_scalar::<_, i64>(&sql);
    for pat in &patterns {
        q = q.bind(pat);
    }
    let ids = q.bind(limit as i64).fetch_all(pool).await?;
    let mut stories = load_stories_by_ids(pool, &ids).await?;
    stories.sort_by(|a, b| {
        b.published_ms
            .cmp(&a.published_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(stories)
}

/// Delete every row across both news tables in one transaction.
pub async fn wipe(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM news_articles")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM news_stories")
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn article(
        outlet: &str,
        topic: Topic,
        title: &str,
        summary: &str,
        url: &str,
        published: OffsetDateTime,
    ) -> NewArticle {
        NewArticle {
            outlet: outlet.to_string(),
            topic,
            title: title.to_string(),
            summary: summary.to_string(),
            url: url.to_string(),
            image_url: None,
            published_ms: ms(published),
        }
    }

    #[tokio::test]
    async fn insert_skips_duplicate_urls_and_same_outlet_titles_without_orphan_stories() {
        let (_d, pool) = pool().await;
        let t = now() - Duration::hours(1);
        let batch = vec![
            article("bbc", Topic::World, "Big Event", "Desc", "https://a/1", t),
            article("bbc", Topic::World, "Other", "Desc", "https://a/1", t),
            article("bbc", Topic::World, "big event", "Desc 2", "https://a/2", t),
            article("nyt", Topic::World, "Big Event", "Desc 3", "https://b/1", t),
        ];
        assert_eq!(insert_articles(&pool, &batch, now()).await.unwrap(), 2);
        let stories: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM news_stories")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stories, 2);
    }

    #[tokio::test]
    async fn embeddings_recent_docs_and_apply_groups_merge_correctly() {
        let (_d, pool) = pool().await;
        let t1 = now() - Duration::hours(2);
        let t2 = now() - Duration::hours(1);
        let old = now() - Duration::hours(80);
        insert_articles(
            &pool,
            &[
                article("bbc", Topic::World, "One", "Summary one", "https://a/1", t1),
                article("reuters", Topic::World, "Two", "", "https://r/1", t2),
                article(
                    "nyt",
                    Topic::World,
                    "Old",
                    "Old summary",
                    "https://n/1",
                    old,
                ),
            ],
            now(),
        )
        .await
        .unwrap();

        // Too old to be grouped, so it is not embedded either.
        let pending = pending_embeddings(&pool, MODEL_NAME, now()).await.unwrap();
        assert_eq!(pending.len(), 2);
        set_embeddings(
            &pool,
            &[
                (pending[0].id, vec![1.0, 0.0]),
                (pending[1].id, vec![1.0, 0.0]),
            ],
            MODEL_NAME,
        )
        .await
        .unwrap();

        let recent = recent_docs(&pool, now()).await.unwrap();
        assert_eq!(recent.len(), 2);

        let s1 = recent.iter().find(|d| d.title == "One").unwrap().story_id;
        let s2 = recent.iter().find(|d| d.title == "Two").unwrap().story_id;
        let (keep, drop_id) = (s1.min(s2), s1.max(s2));
        sqlx::query("UPDATE news_stories SET saved = 1 WHERE id = ?1")
            .bind(drop_id)
            .execute(&pool)
            .await
            .unwrap();
        // The dropped story also holds an article older than the window.
        sqlx::query("UPDATE news_articles SET story_id = ?1 WHERE url = 'https://n/1'")
            .bind(drop_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE news_stories SET summary = 'stale', summary_key = 'old' WHERE id = ?1")
            .bind(keep)
            .execute(&pool)
            .await
            .unwrap();

        apply_groups(&pool, &[vec![pending[0].id, pending[1].id]])
            .await
            .unwrap();
        let merged = get(&pool, keep).await.unwrap().unwrap();
        assert!(merged.saved);
        assert_eq!(merged.summary, None);
        assert!(!merged.summary_current);
        assert_eq!(merged.articles.len(), 3);
        // Title prefers newest non-via_google outlet with summary over newer via_google outlet.
        assert_eq!(merged.title, "One");
        // Image fallback prefers non-via_google article when no image_url exists.
        assert_eq!(merged.image_article, Some(pending[0].id));
        assert!(get(&pool, drop_id).await.unwrap().is_none());

        // Once outside the window the vectors go, the articles stay.
        prune(&pool, now() + Duration::hours(73)).await.unwrap();
        let vectors: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM news_articles WHERE embedding IS NOT NULL")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(vectors, 0);
        assert!(get(&pool, keep).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn prune_keeps_saved_stories_and_drops_old_unsaved() {
        let (_d, pool) = pool().await;
        let old = now() - Duration::days(8);
        let fresh = now() - Duration::hours(3);
        insert_articles(
            &pool,
            &[
                article("bbc", Topic::World, "Old Saved", "S", "https://a/1", old),
                article("bbc", Topic::World, "Old Drop", "S", "https://a/2", old),
                article("bbc", Topic::World, "Fresh", "S", "https://a/3", fresh),
            ],
            now(),
        )
        .await
        .unwrap();
        let saved_story: i64 =
            sqlx::query_scalar("SELECT story_id FROM news_articles WHERE url = 'https://a/1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(set_saved(&pool, saved_story, true).await.unwrap());

        assert_eq!(prune(&pool, now()).await.unwrap(), 1);
        let all = list(&pool, None, false, 0, 10, now()).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].title, "Fresh");
        let saved = list(&pool, None, true, 0, 10, now()).await.unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].title, "Old Saved");
    }

    #[tokio::test]
    async fn list_ranks_multi_outlet_stories_higher_and_filters_by_the_shown_tag() {
        let (_d, pool) = pool().await;
        let t_old = now() - Duration::hours(5);
        let t_new = now() - Duration::hours(1);
        insert_articles(
            &pool,
            &[
                article("bbc", Topic::World, "Single New", "S", "https://a/1", t_new),
                article("bbc", Topic::World, "Multi A", "S", "https://a/2", t_old),
                article("nyt", Topic::Business, "Multi B", "S", "https://b/2", t_old),
            ],
            now(),
        )
        .await
        .unwrap();
        let ids: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM news_articles WHERE url IN ('https://a/2', 'https://b/2') ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        apply_groups(&pool, &[ids]).await.unwrap();

        // Multi-outlet rank: 5 - 6*1 = -1 < single rank 1 - 0 = 1.
        let ranked = list(&pool, None, false, 0, 10, now()).await.unwrap();
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].outlets.len(), 2);
        // Tie between World and Business breaks in enum order (World before Business).
        assert_eq!(ranked[0].topic, Topic::World);
        assert_eq!(ranked[0].topics, vec![Topic::World, Topic::Business]);

        let filtered = |t| list(&pool, Some(t), false, 0, 10, now());
        let world = filtered(Topic::World).await.unwrap();
        assert_eq!(world[0].id, ranked[0].id);
        // Tagged World, so not listed under Business although one source is.
        assert!(filtered(Topic::Business)
            .await
            .unwrap()
            .iter()
            .all(|s| s.id != ranked[0].id));
    }

    #[test]
    fn the_unfiltered_list_shows_two_tech_stories_for_each_other_one() {
        let story = |id, topic| Story {
            id,
            title: String::new(),
            topic,
            topics: vec![topic],
            outlets: Vec::new(),
            articles: Vec::new(),
            image_article: None,
            published_ms: 0,
            saved: false,
            summary: None,
            summary_current: false,
        };
        let mixed = favour_tech(vec![
            story(1, Topic::World),
            story(2, Topic::World),
            story(3, Topic::Ai),
            story(4, Topic::World),
            story(5, Topic::Quantum),
            story(6, Topic::Research),
        ]);
        let ids: Vec<i64> = mixed.iter().map(|s| s.id).collect();
        assert_eq!(ids, [3, 5, 1, 6, 2, 4]);
    }

    #[tokio::test]
    async fn search_escapes_like_wildcards_and_wipe_clears_tables() {
        let (_d, pool) = pool().await;
        let t = now() - Duration::hours(1);
        insert_articles(
            &pool,
            &[
                article(
                    "bbc",
                    Topic::Business,
                    "Growth hits 100%",
                    "Q4_report released",
                    "https://a/1",
                    t,
                ),
                article(
                    "bbc",
                    Topic::Business,
                    "Growth hits 1000",
                    "Q4Xreport released",
                    "https://a/2",
                    t,
                ),
            ],
            now(),
        )
        .await
        .unwrap();

        let hits = search(&pool, &["100%", "Q4_report"], 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Growth hits 100%");

        wipe(&pool).await.unwrap();
        let stories: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM news_stories")
            .fetch_one(&pool)
            .await
            .unwrap();
        let articles: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM news_articles")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((stories, articles), (0, 0));
    }
}
