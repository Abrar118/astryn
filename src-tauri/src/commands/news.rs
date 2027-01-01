//! Tauri commands for the News module.

use std::sync::Arc;

use base64::Engine as _;
use serde::Serialize;
use sqlx::SqlitePool;
use tauri::{AppHandle, Manager, State};
use time::OffsetDateTime;

use super::{AppState, CmdError};
use crate::doc_search::engine::Engine;
use crate::news::outlets::Topic;
use crate::news::refresh::{self, Report};
use crate::news::view::StoryView;
use crate::news::{image, store, summary};

pub const PAGE_SIZE: usize = 20;
pub const SEARCH_LIMIT: usize = 50;
pub const MAX_QUERY_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewsPage {
    pub stories: Vec<StoryView>,
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewsStatus {
    pub refreshing: bool,
    pub last: Option<Report>,
    pub model: bool,
}

pub(crate) async fn list_news_logic(
    pool: &SqlitePool,
    topic: Option<&str>,
    saved: bool,
    offset: usize,
    query: Option<&str>,
    now: OffsetDateTime,
) -> Result<NewsPage, CmdError> {
    if let Some(raw) = query.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.chars().count() > MAX_QUERY_CHARS {
            return Err(CmdError::Assistant("Search query is too long.".to_string()));
        }
        let words: Vec<&str> = raw.split_whitespace().collect();
        let rows = store::search(pool, &words, SEARCH_LIMIT)
            .await
            .map_err(|_| CmdError::Internal)?;
        return Ok(NewsPage {
            stories: rows.iter().map(StoryView::from_story).collect(),
            more: false,
        });
    }

    let parsed_topic = match topic.map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => Some(
            Topic::parse(t)
                .ok_or_else(|| CmdError::Assistant("Unknown news topic.".to_string()))?,
        ),
        None => None,
    };
    let mut rows = store::list(pool, parsed_topic, saved, offset, PAGE_SIZE + 1, now)
        .await
        .map_err(|_| CmdError::Internal)?;
    let more = rows.len() > PAGE_SIZE;
    rows.truncate(PAGE_SIZE);
    Ok(NewsPage {
        stories: rows.iter().map(StoryView::from_story).collect(),
        more,
    })
}

#[tauri::command]
pub async fn list_news(
    state: State<'_, AppState>,
    topic: Option<String>,
    saved: bool,
    offset: u32,
    query: Option<String>,
) -> Result<NewsPage, CmdError> {
    state.require(crate::modules::ModuleId::News)?;
    list_news_logic(
        &state.pool,
        topic.as_deref(),
        saved,
        offset as usize,
        query.as_deref(),
        OffsetDateTime::now_utc(),
    )
    .await
}

#[tauri::command]
pub async fn get_news_story(
    state: State<'_, AppState>,
    id: i64,
) -> Result<Option<StoryView>, CmdError> {
    state.require(crate::modules::ModuleId::News)?;
    let story = store::get(&state.pool, id)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(story.as_ref().map(StoryView::from_story))
}

#[tauri::command]
pub async fn set_news_saved(
    state: State<'_, AppState>,
    id: i64,
    saved: bool,
) -> Result<bool, CmdError> {
    state.require(crate::modules::ModuleId::News)?;
    store::set_saved(&state.pool, id, saved)
        .await
        .map_err(|_| CmdError::Internal)
}

#[tauri::command]
pub async fn refresh_news(app: AppHandle, state: State<'_, AppState>) -> Result<Report, CmdError> {
    state.require(crate::modules::ModuleId::News)?;
    refresh::refresh_now(&app)
        .await
        .map_err(CmdError::Assistant)
}

#[tauri::command]
pub async fn news_status(
    state: State<'_, AppState>,
    engine: State<'_, Arc<Engine>>,
) -> Result<NewsStatus, CmdError> {
    state.require(crate::modules::ModuleId::News)?;
    let refreshing = state.news.lock.try_lock().is_err();
    let last = state
        .news
        .last
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    Ok(NewsStatus {
        refreshing,
        last,
        model: engine.model_present(),
    })
}

#[tauri::command]
pub async fn news_image(
    app: AppHandle,
    state: State<'_, AppState>,
    article_id: i64,
) -> Result<Option<String>, CmdError> {
    state.require(crate::modules::ModuleId::News)?;
    let data_dir = app.path().app_data_dir().map_err(|_| CmdError::Internal)?;
    let loaded = image::load(&data_dir, &state.pool, article_id).await;
    Ok(loaded.map(|(bytes, mime)| {
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        format!("data:{mime};base64,{encoded}")
    }))
}

#[tauri::command]
pub async fn summarise_news_story(
    state: State<'_, AppState>,
    id: i64,
    replace: bool,
) -> Result<StoryView, CmdError> {
    state.require(crate::modules::ModuleId::News)?;
    summary::summarise(&state, id, replace)
        .await
        .map_err(CmdError::Assistant)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::news::store::NewArticle;
    use time::macros::datetime;

    #[tokio::test]
    async fn list_news_paginates_filters_and_validates_query() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        let now = datetime!(2027-01-01 00:00:00 UTC);
        let batch: Vec<NewArticle> = (0..22)
            .map(|i| NewArticle {
                outlet: "bbc".into(),
                topic: if i % 2 == 0 {
                    Topic::World
                } else {
                    Topic::Business
                },
                title: format!("Headline {i}"),
                summary: format!("Summary item {i}"),
                url: format!("https://bbc/{i}"),
                image_url: None,
                published_ms: store::ms(now) - i * 1_000,
            })
            .collect();
        store::insert_articles(&pool, &batch, now).await.unwrap();

        let page1 = list_news_logic(&pool, None, false, 0, None, now)
            .await
            .unwrap();
        assert_eq!(page1.stories.len(), PAGE_SIZE);
        assert!(page1.more);

        let page2 = list_news_logic(&pool, None, false, PAGE_SIZE, None, now)
            .await
            .unwrap();
        assert_eq!(page2.stories.len(), 2);
        assert!(!page2.more);

        let searched = list_news_logic(&pool, None, false, 0, Some("Headline 21"), now)
            .await
            .unwrap();
        assert_eq!(searched.stories.len(), 1);
        assert!(!searched.more);

        let too_long = "x".repeat(MAX_QUERY_CHARS + 1);
        assert!(list_news_logic(&pool, None, false, 0, Some(&too_long), now)
            .await
            .is_err());
        assert!(list_news_logic(&pool, Some("cooking"), false, 0, None, now)
            .await
            .is_err());
    }
}
