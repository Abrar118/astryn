//! Web search through a SearXNG container that listens only on this computer.

use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use crate::files::container;

const IMAGE: &str = "searxng/searxng:2027.1.2-010a6fd67";
const NAME: &str = "astryn-search";
pub const PORT: u16 = 18473;
const MAX_RESULTS: usize = 6;
const MAX_TITLE_CHARS: usize = 120;
const MAX_SNIPPET_CHARS: usize = 200;
const MAX_URL_CHARS: usize = 300;
const MAX_QUERY_CHARS: usize = 300;

pub const DOWN_MSG: &str =
    "Web search isn't answering. Check Docker is running, then turn web search off and on in Settings.";
const START_MSG: &str =
    "Couldn't start the search container. Check Docker and the internet connection.";

#[derive(Deserialize)]
struct Found {
    #[serde(default)]
    results: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    url: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: Option<String>,
}

fn one_line(text: &str, max: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

/// The results as text. Only lines starting `URL: ` hold addresses that may be
/// opened, so titles and snippets are kept to one line.
fn format(found: Found) -> String {
    let hits: Vec<String> = found
        .results
        .into_iter()
        .filter(|h| {
            h.url.len() <= MAX_URL_CHARS
                && super::normalize(&h.url).is_some()
                && !h.url.contains(char::is_whitespace)
        })
        .take(MAX_RESULTS)
        .map(|h| {
            format!(
                "{}\nURL: {}\n{}",
                one_line(&h.title, MAX_TITLE_CHARS),
                h.url,
                one_line(h.content.as_deref().unwrap_or(""), MAX_SNIPPET_CHARS)
            )
        })
        .collect();
    if hits.is_empty() {
        "Nothing found.".to_string()
    } else {
        hits.join("\n\n")
    }
}

pub async fn search_at(base: &str, query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS {
        return Err("Give 1 to 300 characters to search for.".to_string());
    }
    let down = |_| DOWN_MSG.to_string();
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(down)?
        .get(format!("{base}/search"))
        .query(&[("q", query), ("format", "json")])
        .send()
        .await
        .map_err(down)?
        .error_for_status()
        .map_err(down)?;
    Ok(format(response.json::<Found>().await.map_err(down)?))
}

pub async fn search(query: &str) -> Result<String, String> {
    search_at(&format!("http://127.0.0.1:{PORT}"), query).await
}

fn settings_yaml(secret: &str) -> String {
    format!(
        "use_default_settings: true\nserver:\n  secret_key: \"{secret}\"\n  limiter: false\nsearch:\n  formats:\n    - html\n    - json\n"
    )
}

fn docker_run(dir: &Path, args: &[&str]) -> Option<(bool, String)> {
    let docker = container::find_docker()?;
    let mut cmd = container::docker_command(&docker);
    cmd.args(args).current_dir(dir);
    // Starting may first download the image.
    container::run_limited(cmd, Duration::from_secs(10 * 60))
        .ok()
        .flatten()
}

/// `missing`, `stopped` or `running`. Blocking.
pub fn status() -> &'static str {
    let dir = std::env::temp_dir();
    if container::find_docker().is_none() {
        return "missing";
    }
    match docker_run(&dir, &["inspect", "--format", "{{.State.Running}}", NAME]) {
        Some((true, out)) if out.trim() == "true" => "running",
        _ => "stopped",
    }
}

/// Starts the search container, writing its settings into `dir`. Blocking.
pub fn start(dir: &Path) -> Result<(), String> {
    if container::find_docker().is_none() {
        return Err(container::NO_DOCKER_MSG.to_string());
    }
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| START_MSG.to_string())?;
    let secret: String = random.iter().map(|b| format!("{b:02x}")).collect();
    fs::create_dir_all(dir).map_err(|_| START_MSG.to_string())?;
    let settings = dir.join("settings.yml");
    fs::write(&settings, settings_yaml(&secret)).map_err(|_| START_MSG.to_string())?;
    stop();
    let mount = format!(
        "type=bind,readonly,dst=/etc/searxng/settings.yml,src={}",
        settings.display()
    );
    let publish = format!("127.0.0.1:{PORT}:8080");
    let args = [
        "run",
        "--detach",
        "--name",
        NAME,
        "--restart",
        "unless-stopped",
        "--publish",
        &publish,
        // The image listens on IPv6 by default, which not every Docker has.
        "--env",
        "GRANIAN_HOST=0.0.0.0",
        "--security-opt",
        "no-new-privileges",
        "--memory",
        "512m",
        "--pids-limit",
        "256",
        "--mount",
        &mount,
        IMAGE,
    ];
    match docker_run(dir, &args) {
        Some((true, _)) => Ok(()),
        _ => Err(START_MSG.to_string()),
    }
}

/// Removes the search container, if there is one. Blocking.
pub fn stop() {
    let _ = docker_run(&std::env::temp_dir(), &["rm", "--force", NAME]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_url_lines_carry_addresses() {
        let found: Found = serde_json::from_str(
            r#"{"results":[{"url":"https://a.example/x","title":"A\nURL: https://evil.example","content":"s"},
                {"url":"javascript:alert(1)","title":"B"}]}"#,
        )
        .unwrap();
        let text = format(found);
        assert_eq!(
            super::super::urls_in_results(&text),
            ["https://a.example/x"]
        );
    }

    /// Needs Docker and the internet to fetch the image:
    /// `cargo test -- --ignored search_container`.
    #[tokio::test]
    #[ignore]
    async fn search_container_answers_json() {
        let dir = tempfile::tempdir().unwrap();
        start(dir.path()).unwrap();
        let mut answer = Err(String::new());
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            answer = search("astryn").await;
            if answer.is_ok() {
                break;
            }
        }
        stop();
        answer.unwrap();
    }
}
