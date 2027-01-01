//! Read-only news tools for the local assistant.

use serde::Deserialize;
use serde_json::{json, Value};
use time::{OffsetDateTime, UtcOffset};

use super::tools::{parse, R};
use crate::commands::AppState;
use crate::news::outlets::{self, Topic};
use crate::news::view::StoryView;
use crate::news::{feed, store};

const DEFAULT_LIMIT: usize = 10;
const MAX_LIMIT: u32 = 20;
const MAX_QUERY_CHARS: usize = 200;
const MAX_STORY_ARTICLES: usize = 12;
const MAX_ARTICLE_CHARS: usize = 600;

#[derive(Deserialize)]
struct ListNewsArgs {
    topic: Option<String>,
    query: Option<String>,
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoryArgs {
    story_id: i64,
}

fn validate_list_args(a: &ListNewsArgs) -> Result<(Option<Topic>, Option<&str>, usize), String> {
    let topic = match a.topic.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => Some(Topic::parse(t).ok_or_else(|| "Unknown news topic.".to_string())?),
        None => None,
    };
    let query = a.query.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(q) = query {
        if q.chars().count() > MAX_QUERY_CHARS {
            return Err("Search query is too long.".to_string());
        }
    }
    let limit = match a.limit {
        Some(n) if (1..=MAX_LIMIT).contains(&n) => n as usize,
        Some(_) => return Err("Limit must be between 1 and 20.".to_string()),
        None => DEFAULT_LIMIT,
    };
    Ok((topic, query, limit))
}

pub(super) fn check_list_args(args: Value) -> Result<(), String> {
    let a = parse::<ListNewsArgs>(args)?;
    validate_list_args(&a).map(|_| ())
}

pub(super) fn check_story_args(args: Value) -> Result<(), String> {
    parse::<StoryArgs>(args).map(|_| ())
}

fn format_dhaka_ms(ms: i64) -> String {
    let nanos = i128::from(ms) * 1_000_000;
    let Ok(dt) = OffsetDateTime::from_unix_timestamp_nanos(nanos) else {
        return String::new();
    };
    let local = dt.to_offset(UtcOffset::from_hms(6, 0, 0).expect("valid offset"));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.year(),
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute(),
    )
}

pub async fn list_news(state: &AppState, args: Value) -> R {
    let a = parse::<ListNewsArgs>(args)?;
    let (topic, query, limit) = validate_list_args(&a)?;
    let stories = match query {
        Some(q) => {
            let words: Vec<&str> = q.split_whitespace().collect();
            let mut rows = store::search(&state.pool, &words, 50)
                .await
                .map_err(|_| "Internal error.".to_string())?;
            if let Some(t) = topic {
                rows.retain(|s| s.topics.contains(&t));
            }
            rows.truncate(limit);
            rows
        }
        None => store::list(
            &state.pool,
            topic,
            false,
            0,
            limit,
            OffsetDateTime::now_utc(),
        )
        .await
        .map_err(|_| "Internal error.".to_string())?,
    };
    let out: Vec<Value> = stories
        .iter()
        .map(|s| {
            let v = StoryView::from_story(s);
            json!({
                "storyId": v.id,
                "title": v.title,
                "topic": v.topic,
                "time": format_dhaka_ms(v.published_ms),
                "outlets": v.outlets.iter().map(|o| json!({
                    "id": o.id,
                    "name": o.name,
                    "lean": o.lean,
                })).collect::<Vec<_>>(),
                "missing": v.coverage.missing,
                "links": v.articles.iter().take(MAX_STORY_ARTICLES).map(|art| json!({
                    "outlet": art.outlet,
                    "url": art.url,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({ "stories": out }))
}

pub async fn get_news_story(state: &AppState, args: Value) -> R {
    let a = parse::<StoryArgs>(args)?;
    let story = store::get(&state.pool, a.story_id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| "That story is no longer available.".to_string())?;
    let v = StoryView::from_story(&story);
    let articles: Vec<Value> = story
        .articles
        .iter()
        .take(MAX_STORY_ARTICLES)
        .map(|art| {
            let info = outlets::outlet(&art.outlet);
            json!({
                "outlet": art.outlet,
                "outletName": info.map(|o| o.name).unwrap_or(art.outlet.as_str()),
                "lean": info.and_then(|o| o.lean),
                "title": art.title,
                "text": feed::truncate_chars(&art.summary, MAX_ARTICLE_CHARS),
                "url": art.url,
                "time": format_dhaka_ms(art.published_ms),
            })
        })
        .collect();
    Ok(json!({
        "storyId": v.id,
        "title": v.title,
        "topic": v.topic,
        "time": format_dhaka_ms(v.published_ms),
        "outlets": v.outlets.iter().map(|o| json!({
            "id": o.id,
            "name": o.name,
            "lean": o.lean,
        })).collect::<Vec<_>>(),
        "missing": v.coverage.missing,
        "articles": articles,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_state;
    use crate::modules::ModuleId;
    use crate::news::store::NewArticle;
    use time::macros::datetime;

    #[tokio::test]
    async fn tools_return_dhaka_time_and_cap_article_text_and_count() {
        let (_d, state) = test_state(&[ModuleId::News]).await;
        let now = datetime!(2027-01-01 00:00:00 UTC);
        let long = "a".repeat(800);
        let batch: Vec<NewArticle> = (0..14)
            .map(|i| NewArticle {
                outlet: if i % 2 == 0 { "bbc" } else { "guardian" }.into(),
                topic: Topic::World,
                title: format!("Title {i}"),
                summary: long.clone(),
                url: format!("https://example/{i}"),
                image_url: None,
                published_ms: store::ms(now) - i * 1_000,
            })
            .collect();
        store::insert_articles(&state.pool, &batch, now)
            .await
            .unwrap();
        let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM news_articles ORDER BY id")
            .fetch_all(&state.pool)
            .await
            .unwrap();
        store::apply_groups(&state.pool, &[ids]).await.unwrap();

        let listed = list_news(&state, json!({ "topic": "world", "limit": 5 }))
            .await
            .unwrap();
        let story = &listed["stories"][0];
        // 2027-01-01 00:00 UTC = 2027-01-01 06:00 Asia/Dhaka.
        assert_eq!(story["time"], "2027-01-01 06:00");
        assert_eq!(story["outlets"].as_array().unwrap().len(), 2);

        let sid = story["storyId"].as_i64().unwrap();
        let detail = get_news_story(&state, json!({ "storyId": sid }))
            .await
            .unwrap();
        let arts = detail["articles"].as_array().unwrap();
        assert_eq!(arts.len(), MAX_STORY_ARTICLES);
        assert_eq!(arts[0]["text"].as_str().unwrap().chars().count(), 600);

        assert!(check_list_args(json!({ "limit": 0 })).is_err());
        assert!(check_list_args(json!({ "limit": 21 })).is_err());
        assert!(check_list_args(json!({ "topic": "sports" })).is_err());
    }
}
