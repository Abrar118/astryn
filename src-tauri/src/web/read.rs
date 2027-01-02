//! Reading one web page as plain text, with the same guards as link previews:
//! only public addresses, checked again on every redirect.

use std::future::Future;
use std::net::SocketAddr;

use dom_smoothie::Readability;

use crate::link_preview::fetch::{pinned_client, read_capped, resolve_public_addr, MAX_REDIRECTS};
use crate::link_preview::url::validate_preview_url;

const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 12_000;

pub const REFUSED_MSG: &str = "That address can't be opened.";
const NETWORK_MSG: &str = "Couldn't reach that page.";
const NOT_TEXT_MSG: &str = "That page has no text to read.";
const TOO_BIG_MSG: &str = "That page is too big to read.";

/// The page's main text, cut to what fits in the chat.
fn main_text(html: &str, url: &str) -> Option<String> {
    let article = Readability::new(html, Some(url), None).ok()?.parse().ok()?;
    let mut out = article.title.trim().to_string();
    let mut blank = false;
    for line in article.text_content.lines().map(str::trim) {
        if line.is_empty() {
            blank = true;
            continue;
        }
        out.push_str(if blank { "\n\n" } else { "\n" });
        out.push_str(line);
        blank = false;
    }
    Some(out)
}

fn cut(mut text: String) -> String {
    if let Some((at, _)) = text.char_indices().nth(MAX_TEXT_CHARS) {
        text.truncate(at);
        text.push_str("\n[cut]");
    }
    text
}

async fn read_with<F, Fut>(requested: &str, resolve: F) -> Result<String, String>
where
    F: Fn(reqwest::Url) -> Fut,
    Fut: Future<Output = Option<SocketAddr>>,
{
    let refused = |_| REFUSED_MSG.to_string();
    let mut current = validate_preview_url(requested).map_err(refused)?;
    for _ in 0..MAX_REDIRECTS {
        let addr = resolve(current.clone())
            .await
            .ok_or_else(|| REFUSED_MSG.to_string())?;
        let client = pinned_client(&current, addr).map_err(refused)?;
        let response = client
            .get(current.clone())
            .header(reqwest::header::ACCEPT, "text/html,text/plain")
            .send()
            .await
            .map_err(|_| NETWORK_MSG.to_string())?;
        let status = response.status();
        if status.is_redirection() {
            let next = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|to| current.join(to).ok())
                .ok_or_else(|| NETWORK_MSG.to_string())?;
            current = validate_preview_url(next.as_str()).map_err(refused)?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("The page answered with error {}.", status.as_u16()));
        }
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let html = matches!(mime.as_str(), "text/html" | "application/xhtml+xml");
        if !html && mime != "text/plain" {
            return Err(NOT_TEXT_MSG.to_string());
        }
        let body = read_capped(response, MAX_PAGE_BYTES)
            .await
            .map_err(|_| TOO_BIG_MSG.to_string())?;
        let body = String::from_utf8_lossy(&body).into_owned();
        let text = if html {
            let url = current.to_string();
            // Parsing is CPU work.
            tauri::async_runtime::spawn_blocking(move || main_text(&body, &url))
                .await
                .ok()
                .flatten()
                .ok_or_else(|| NOT_TEXT_MSG.to_string())?
        } else {
            body
        };
        return Ok(cut(text));
    }
    Err(NETWORK_MSG.to_string())
}

pub async fn read_page(url: &str) -> Result<String, String> {
    read_with(
        url,
        |url| async move { resolve_public_addr(&url).await.ok() },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A one-page server on this computer.
    async fn serve(response: String) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0u8; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        addr
    }

    fn page(content_type: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// `public.test` is served locally; every other name gets the real check.
    async fn read(url: &str, local: SocketAddr) -> Result<String, String> {
        read_with(url, |url| async move {
            if url.host_str() == Some("public.test") {
                Some(local)
            } else {
                resolve_public_addr(&url).await.ok()
            }
        })
        .await
    }

    #[tokio::test]
    async fn private_addresses_are_refused() {
        for url in [
            "http://127.0.0.1/",
            "http://localhost:8080/",
            "http://10.0.0.5/x",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data",
            "http://[::1]/",
            "file:///etc/passwd",
            "http://user:pw@example.com/",
        ] {
            assert_eq!(read_page(url).await.unwrap_err(), REFUSED_MSG, "{url}");
        }
    }

    #[tokio::test]
    async fn a_redirect_to_a_private_address_is_refused() {
        let local = serve(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_string(),
        )
        .await;
        let err = read("http://public.test/", local).await.unwrap_err();
        assert_eq!(err, REFUSED_MSG);
    }

    #[tokio::test]
    async fn a_page_gives_its_main_text_and_a_very_large_one_is_cut_or_refused() {
        let paragraph = "<p>The quick brown fox jumps over the lazy dog, বাংলা too.</p>";
        let html = format!(
            "<html><head><title>Fox</title><script>steal()</script></head><body><nav>Menu</nav><article>{}</article></body></html>",
            paragraph.repeat(20)
        );
        let local = serve(page("text/html; charset=utf-8", &html)).await;
        let text = read("http://public.test/", local).await.unwrap();
        assert!(
            text.contains("quick brown fox") && text.contains("বাংলা"),
            "{text}"
        );
        assert!(!text.contains("steal()"));

        let long = serve(page("text/plain", &"x".repeat(MAX_TEXT_CHARS + 10))).await;
        assert!(read("http://public.test/", long)
            .await
            .unwrap()
            .ends_with("[cut]"));
        let huge = serve(page("text/plain", &"x".repeat(MAX_PAGE_BYTES + 1))).await;
        assert_eq!(
            read("http://public.test/", huge).await.unwrap_err(),
            TOO_BIG_MSG
        );
        let image = serve(page("image/png", "x")).await;
        assert_eq!(
            read("http://public.test/", image).await.unwrap_err(),
            NOT_TEXT_MSG
        );
    }
}
