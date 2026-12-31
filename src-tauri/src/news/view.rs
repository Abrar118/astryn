//! Read view built from stored news stories, including outlet metadata and
//! lean-coverage summary.

use std::collections::HashSet;

use serde::Serialize;

use super::outlets::{self, Lean, Topic};
use super::store::Story;
use super::summary::Summary;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutletView {
    pub id: String,
    pub name: String,
    pub lean: Option<Lean>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArticleView {
    pub id: i64,
    pub outlet: String,
    pub title: String,
    pub summary: String,
    pub url: String,
    pub published_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub left: usize,
    pub centre: usize,
    pub right: usize,
    pub unrated: usize,
    pub missing: Option<Lean>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryView {
    pub id: i64,
    pub title: String,
    pub topic: Topic,
    pub topics: Vec<Topic>,
    pub published_ms: i64,
    pub saved: bool,
    pub has_image: bool,
    pub image_article: Option<i64>,
    pub outlets: Vec<OutletView>,
    pub articles: Vec<ArticleView>,
    pub coverage: Coverage,
    pub summary: Option<Summary>,
    pub summary_current: bool,
}

impl StoryView {
    pub fn from_story(story: &Story) -> Self {
        let mut seen = HashSet::new();
        let mut outlet_views = Vec::new();
        let mut left = 0usize;
        let mut centre = 0usize;
        let mut right = 0usize;
        let mut unrated = 0usize;

        for id in &story.outlets {
            if !seen.insert(id.as_str()) {
                continue;
            }
            let view = match outlets::outlet(id) {
                Some(o) => OutletView {
                    id: o.id.to_string(),
                    name: o.name.to_string(),
                    lean: o.lean,
                    note: o.note.to_string(),
                },
                None => OutletView {
                    id: id.clone(),
                    name: id.clone(),
                    lean: None,
                    note: String::new(),
                },
            };
            match view.lean {
                Some(Lean::Left) => left += 1,
                Some(Lean::Centre) => centre += 1,
                Some(Lean::Right) => right += 1,
                None => unrated += 1,
            }
            outlet_views.push(view);
        }

        let rated = left + centre + right;
        let missing = if rated >= 3 {
            match (left, right) {
                (0, r) if r > 0 => Some(Lean::Left),
                (l, 0) if l > 0 => Some(Lean::Right),
                _ => None,
            }
        } else {
            None
        };

        let articles = story
            .articles
            .iter()
            .map(|a| ArticleView {
                id: a.id,
                outlet: a.outlet.clone(),
                title: a.title.clone(),
                summary: a.summary.clone(),
                url: a.url.clone(),
                published_ms: a.published_ms,
            })
            .collect();

        let summary = story
            .summary
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Summary>(raw).ok());
        let summary_current = story.summary_current && summary.is_some();

        Self {
            id: story.id,
            title: story.title.clone(),
            topic: story.topic,
            topics: story.topics.clone(),
            published_ms: story.published_ms,
            saved: story.saved,
            has_image: story.image_article.is_some(),
            image_article: story.image_article,
            outlets: outlet_views,
            articles,
            coverage: Coverage {
                left,
                centre,
                right,
                unrated,
                missing,
            },
            summary,
            summary_current,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::news::store::ArticleRow;
    use serde_json::json;

    fn story(outlets: Vec<&str>, summary: Option<&str>, summary_current: bool) -> Story {
        let articles = outlets
            .iter()
            .enumerate()
            .map(|(i, o)| ArticleRow {
                id: (i + 1) as i64,
                story_id: 7,
                outlet: (*o).to_string(),
                topic: Topic::World,
                title: format!("Headline {i}"),
                summary: format!("Text {i}"),
                url: format!("https://example.com/{i}"),
                image_url: None,
                published_ms: 1_000 + i as i64,
            })
            .collect();
        Story {
            id: 7,
            title: "Main headline".to_string(),
            topic: Topic::World,
            topics: vec![Topic::World],
            outlets: outlets.into_iter().map(String::from).collect(),
            articles,
            image_article: Some(1),
            published_ms: 1_000,
            saved: true,
            summary: summary.map(String::from),
            summary_current,
        }
    }

    #[test]
    fn coverage_counts_distinct_outlets_and_flags_missing_side() {
        // Two left + one centre = 3 rated, right = 0 -> missing right.
        let right_missing = StoryView::from_story(&story(
            vec!["guardian", "guardian", "nyt", "bbc"],
            None,
            false,
        ));
        assert_eq!(
            right_missing.coverage,
            Coverage {
                left: 2,
                centre: 1,
                right: 0,
                unrated: 0,
                missing: Some(Lean::Right),
            }
        );
        assert_eq!(right_missing.outlets.len(), 3);

        // Two right + one centre = 3 rated, left = 0 -> missing left.
        let left_missing = StoryView::from_story(&story(vec!["wsj", "fox", "bbc"], None, false));
        assert_eq!(left_missing.coverage.missing, Some(Lean::Left));

        // Only 2 rated (plus unrated) -> missing is None.
        let too_few = StoryView::from_story(&story(
            vec!["guardian", "bbc", "daily-star", "prothom-alo"],
            None,
            false,
        ));
        assert_eq!(
            too_few.coverage,
            Coverage {
                left: 1,
                centre: 1,
                right: 0,
                unrated: 2,
                missing: None,
            }
        );

        // 3 centre outlets with neither left nor right -> missing is None.
        let all_centre = StoryView::from_story(&story(vec!["bbc", "dw", "france24"], None, false));
        assert_eq!(all_centre.coverage.missing, None);

        // Both left and right present -> missing is None.
        let balanced = StoryView::from_story(&story(vec!["guardian", "bbc", "wsj"], None, false));
        assert_eq!(balanced.coverage.missing, None);
    }

    #[test]
    fn serializes_camel_case_and_checks_stored_summary_json() {
        let sum_json = json!({
            "summary": "Neutral recap.",
            "agreed": ["Both agree."],
            "differs": [],
            "framing": []
        })
        .to_string();
        let view = StoryView::from_story(&story(vec!["bbc", "wsj", "fox"], Some(&sum_json), true));
        assert!(view.has_image);
        assert!(view.summary_current);
        assert_eq!(view.summary.as_ref().unwrap().summary, "Neutral recap.");

        let val = serde_json::to_value(&view).unwrap();
        assert_eq!(val["publishedMs"], 1_000);
        assert_eq!(val["hasImage"], true);
        assert_eq!(val["imageArticle"], 1);
        assert_eq!(val["summaryCurrent"], true);
        assert_eq!(val["coverage"]["missing"], "left");
        assert_eq!(val["articles"][0]["publishedMs"], 1_000);

        // Corrupt stored summary clears summary and summaryCurrent.
        let bad = StoryView::from_story(&story(vec!["bbc"], Some("{not-json"), true));
        assert_eq!(bad.summary, None);
        assert!(!bad.summary_current);
    }
}
