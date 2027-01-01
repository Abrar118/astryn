//! Runs the installed Tailscale CLI to put phone access behind HTTPS on the
//! tailnet. Only `serve`, never `funnel`, and it leaves other serve setups alone.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::server::DEFAULT_PORT;

const TIMEOUT: Duration = Duration::from_secs(20);
const FAILED: &str = "Couldn't run Tailscale.";
const SOMETHING_ELSE: &str =
    "Tailscale is already serving something else on this PC, so Astryn left it alone.";

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Serving {
    Off,
    Astryn,
    Other,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Tailscale {
    pub installed: bool,
    pub signed_in: bool,
    pub name: Option<String>,
    pub serving: Serving,
    /// Set when the tailnet still has to allow HTTPS serving.
    pub approval_url: Option<String>,
}

/// Fixed install places only, so nothing earlier in PATH can stand in for it.
fn find() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = if cfg!(windows) {
        std::env::var_os("ProgramFiles")
            .map(|dir| PathBuf::from(dir).join("Tailscale").join("tailscale.exe"))
            .into_iter()
            .collect()
    } else {
        [
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
            "/usr/bin/tailscale",
            "/usr/local/bin/tailscale",
            "/opt/homebrew/bin/tailscale",
        ]
        .map(PathBuf::from)
        .to_vec()
    };
    candidates.into_iter().find(|p| p.is_file())
}

/// Returns whether it succeeded and everything it printed, also when it had to
/// be stopped: `serve` prints a link and then waits when it needs approval.
async fn run(exe: &PathBuf, args: &[&str]) -> Result<(bool, String, String), String> {
    let mut command = Command::new(exe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = command.spawn().map_err(|_| FAILED.to_string())?;
    let (Some(mut out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(FAILED.to_string());
    };
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let ok = tokio::time::timeout(TIMEOUT, async {
        let _ = tokio::join!(out.read_to_end(&mut stdout), err.read_to_end(&mut stderr));
        child.wait().await.is_ok_and(|status| status.success())
    })
    .await
    .unwrap_or(false);
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Ok((ok, text(&stdout), text(&stderr)))
}

/// `(signed in, this PC's tailnet name)` from `tailscale status --json`.
fn parse_status(json: &str) -> (bool, Option<String>) {
    let value: Value = serde_json::from_str(json).unwrap_or_default();
    let signed_in = value["BackendState"] == "Running";
    let name = value["Self"]["DNSName"]
        .as_str()
        .map(|n| n.trim_end_matches('.').to_string())
        .filter(|n| !n.is_empty());
    (signed_in, name)
}

/// What `tailscale serve status --json` has on HTTPS port 443.
fn parse_serving(json: &str, port: u16) -> Serving {
    let value: Value = serde_json::from_str(json).unwrap_or_default();
    if value["TCP"]["443"].is_null() {
        return Serving::Off;
    }
    let ours = format!("http://127.0.0.1:{port}");
    let all_ours = value["Web"].as_object().is_some_and(|sites| {
        sites
            .iter()
            .filter(|(site, _)| site.ends_with(":443"))
            .flat_map(|(_, site)| site["Handlers"].as_object().into_iter().flatten())
            .all(|(path, handler)| path == "/" && handler["Proxy"] == ours.as_str())
    });
    if all_ours {
        Serving::Astryn
    } else {
        Serving::Other
    }
}

fn approval_url(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .find(|word| word.starts_with("https://login.tailscale.com/"))
        .map(str::to_string)
}

pub async fn status() -> Result<Tailscale, String> {
    let mut found = Tailscale {
        installed: false,
        signed_in: false,
        name: None,
        serving: Serving::Off,
        approval_url: None,
    };
    let Some(exe) = find() else {
        return Ok(found);
    };
    found.installed = true;
    let (_, json, _) = run(&exe, &["status", "--json"]).await?;
    (found.signed_in, found.name) = parse_status(&json);
    if found.signed_in {
        let (ok, json, _) = run(&exe, &["serve", "status", "--json"]).await?;
        if !ok {
            return Err(FAILED.to_string());
        }
        found.serving = parse_serving(&json, DEFAULT_PORT);
    }
    Ok(found)
}

pub async fn set_serve(on: bool) -> Result<Tailscale, String> {
    let before = status().await?;
    let Some(exe) = find() else {
        return Err("Tailscale isn't installed on this PC.".to_string());
    };
    if !before.signed_in {
        return Err("Sign in to Tailscale first.".to_string());
    }
    let port = DEFAULT_PORT.to_string();
    let args: &[&str] = match (on, before.serving) {
        (_, Serving::Other) => return Err(SOMETHING_ELSE.to_string()),
        (true, Serving::Astryn) | (false, Serving::Off) => return Ok(before),
        (true, Serving::Off) => &["serve", "--bg", &port],
        (false, Serving::Astryn) => &["serve", "--https=443", "off"],
    };
    let (ok, stdout, stderr) = run(&exe, args).await?;
    if let Some(url) = approval_url(&stdout).or_else(|| approval_url(&stderr)) {
        return Ok(Tailscale {
            approval_url: Some(url),
            ..before
        });
    }
    if !ok {
        let reason = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(format!("{FAILED} {}", reason.trim()).trim().to_string());
    }
    status().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_name_and_sign_in_state() {
        let json = r#"{"BackendState":"Running","Self":{"DNSName":"my-pc.tail1.ts.net."}}"#;
        assert_eq!(
            parse_status(json),
            (true, Some("my-pc.tail1.ts.net".into()))
        );
        assert_eq!(
            parse_status(r#"{"BackendState":"NeedsLogin"}"#),
            (false, None)
        );
        assert_eq!(parse_status("not json"), (false, None));
    }

    #[test]
    fn tells_our_serve_setup_from_someone_elses() {
        let site = |proxy: &str| {
            format!(
                r#"{{"TCP":{{"443":{{"HTTPS":true}}}},"Web":{{"pc.ts.net:443":{{"Handlers":{{"/":{{"Proxy":"{proxy}"}}}}}}}}}}"#
            )
        };
        assert_eq!(parse_serving("{}", 47822), Serving::Off);
        assert_eq!(
            parse_serving(&site("http://127.0.0.1:47822"), 47822),
            Serving::Astryn
        );
        assert_eq!(
            parse_serving(&site("http://127.0.0.1:3000"), 47822),
            Serving::Other
        );
        let raw_tcp = r#"{"TCP":{"443":{"TCPForward":"127.0.0.1:22"}}}"#;
        assert_eq!(parse_serving(raw_tcp, 47822), Serving::Other);
    }

    #[test]
    fn finds_only_a_tailscale_approval_link() {
        let out = "Serve is not enabled.\n  https://login.tailscale.com/f/serve?node=abc\n";
        assert_eq!(
            approval_url(out).as_deref(),
            Some("https://login.tailscale.com/f/serve?node=abc")
        );
        assert_eq!(approval_url("see https://example.com/x"), None);
    }
}
