//! Web search and page reading for the assistant while it works on files. Both
//! are off until the owner turns them on.

pub mod read;
pub mod search;

use std::collections::HashSet;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::db;

const ON_KEY: &str = "web_tools_enabled";
pub const NOT_ALLOWED_MSG: &str =
    "Only an address the owner typed, or one a search in this chat returned, can be opened.";

pub async fn is_on(pool: &SqlitePool) -> bool {
    matches!(db::load_setting(pool, ON_KEY).await, Ok(Some(v)) if v == "true")
}

pub async fn set_on(pool: &SqlitePool, on: bool) -> Result<(), String> {
    db::save_setting(pool, ON_KEY, if on { "true" } else { "false" })
        .await
        .map_err(|_| "Internal error.".to_string())
}

/// One form for comparing addresses. The part after `#` never leaves the
/// computer, so it doesn't count.
pub fn normalize(url: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(url).ok()?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

/// The addresses in what the owner typed.
pub fn urls_in_text(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_whitespace() || "<>\"'`".contains(c))
        .filter_map(|word| {
            let start = word.find("http://").or_else(|| word.find("https://"))?;
            Some(word[start..].trim_end_matches(['.', ',', ';', ':', ')', ']', '!', '?', '।']))
        })
        .collect()
}

/// The addresses a search returned.
pub fn urls_in_results(result: &str) -> Vec<&str> {
    result
        .lines()
        .filter_map(|line| line.strip_prefix("URL: "))
        .collect()
}

/// The web tools of one turn, with the addresses that may be opened.
pub struct Session {
    allowed: Mutex<HashSet<String>>,
}

impl Session {
    /// `typed` holds the owner's messages in this chat, and `searched` the
    /// results of earlier searches in it.
    pub fn new<'a>(
        typed: impl IntoIterator<Item = &'a str>,
        searched: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let allowed = typed
            .into_iter()
            .flat_map(urls_in_text)
            .chain(searched.into_iter().flat_map(urls_in_results))
            .filter_map(normalize)
            .collect();
        Self {
            allowed: Mutex::new(allowed),
        }
    }

    fn allows(&self, url: &str) -> bool {
        normalize(url).is_some_and(|url| {
            self.allowed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&url)
        })
    }

    pub async fn search(&self, arguments: &str) -> Result<String, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            query: String,
        }
        let args: Args =
            serde_json::from_str(arguments).map_err(|_| "Invalid arguments.".to_string())?;
        let result = search::search(&args.query).await?;
        self.allowed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(urls_in_results(&result).into_iter().filter_map(normalize));
        Ok(result)
    }

    pub async fn read(&self, arguments: &str) -> Result<String, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Args {
            url: String,
        }
        let args: Args =
            serde_json::from_str(arguments).map_err(|_| "Invalid arguments.".to_string())?;
        if !self.allows(&args.url) {
            return Err(NOT_ALLOWED_MSG.to_string());
        }
        read::read_page(&args.url).await
    }
}

fn def(name: &str, description: &str, field: &str) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": {
                "type": "object",
                "properties": { field: { "type": "string" } },
                "required": [field],
                "additionalProperties": false
            }
        }
    })
}

pub fn definitions() -> Vec<Value> {
    vec![
        def(
            "web_search",
            "Search the web. The search words leave this computer, so don't put private text in them.",
            "query",
        ),
        def(
            "read_web_page",
            "Read the text of a page. Only an address the owner typed or one from web_search works.",
            "url",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_typed_or_searched_addresses_can_be_read() {
        let session = Session::new(
            ["look at https://example.com/a?x=1, please"],
            ["Title\nURL: https://found.example/page\nsee https://inside-snippet.example"],
        );
        assert!(session.allows("https://example.com/a?x=1"));
        assert!(session.allows("https://example.com/a?x=1#part"));
        assert!(session.allows("https://found.example/page"));
        for url in [
            "https://example.com/a?x=2",
            "https://example.com/a?x=1&leak=secret",
            "https://inside-snippet.example",
            "https://evil.example/?d=secret",
        ] {
            let args = json!({ "url": url }).to_string();
            assert_eq!(
                session.read(&args).await.unwrap_err(),
                NOT_ALLOWED_MSG,
                "{url}"
            );
        }
    }
}
