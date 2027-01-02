//! The readable text of one Gmail message: MIME walk, charset decoding, HTML to
//! plain text and quoted-reply removal. No I/O: attachments and remote content
//! are never fetched, and the text must never reach a log or an error.

use std::sync::OnceLock;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use regex::Regex;
use scraper::node::Element;
use scraper::{Html, Node};
use serde_json::Value;

use super::client::cap_text;
use super::gmail::part_header;

pub const MAX_BODY_CHARS: usize = 20_000;
/// Per message. HTML beyond this is not parsed: hostile markup is slow to parse.
const MAX_HTML_BYTES: usize = 128 * 1024;
/// Per part. Far more than `MAX_BODY_CHARS` needs, even with long quotes.
const MAX_PLAIN_BYTES: usize = 512 * 1024;

/// The message text of a `payload` (a `format=full` MIME tree), preferring
/// `text/plain` over `text/html`. `None` when it has no readable text.
pub fn body_text(payload: &Value) -> Option<String> {
    let (_, text) = extract(payload, &mut { MAX_HTML_BYTES })?;
    let text: String = tidy(&strip_quoted(&text))
        .chars()
        .take(MAX_BODY_CHARS)
        .collect();
    Some(text).filter(|t| !t.is_empty())
}

/// `(came from text/plain only, text)` of one MIME part.
fn extract(part: &Value, html_left: &mut usize) -> Option<(bool, String)> {
    let mime = part
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let attached = part
        .get("filename")
        .and_then(Value::as_str)
        .is_some_and(|f| !f.is_empty())
        || part_header(part, "Content-Disposition")
            .is_some_and(|d| d.trim().to_ascii_lowercase().starts_with("attachment"));
    if attached || mime.starts_with("message/") {
        return None;
    }
    // Recursion is bounded: serde_json refuses deeply nested documents.
    if let Some(parts) = part.get("parts").and_then(Value::as_array) {
        let mut found: Vec<(bool, String)> =
            parts.iter().filter_map(|p| extract(p, html_left)).collect();
        if found.is_empty() {
            return None;
        }
        if mime == "multipart/alternative" {
            let best = found.iter().position(|f| f.0).unwrap_or(0);
            return Some(found.swap_remove(best));
        }
        let plain = found.iter().all(|f| f.0);
        let texts: Vec<String> = found.into_iter().map(|f| f.1).collect();
        return Some((plain, texts.join("\n\n")));
    }
    let plain = match mime.as_str() {
        "text/plain" => true,
        "text/html" => false,
        _ => return None,
    };
    let data = part.pointer("/body/data")?.as_str()?;
    let bytes = URL_SAFE_NO_PAD.decode(data.trim_end_matches('=')).ok()?;
    let text = decode_charset(&bytes, part_header(part, "Content-Type"));
    let text = if plain {
        cap_text(text, MAX_PLAIN_BYTES).0
    } else {
        let html = cap_text(text, *html_left).0;
        *html_left -= html.len().min(*html_left);
        html_to_text(&html)
    };
    Some((plain, text)).filter(|(_, t)| !t.trim().is_empty())
}

/// Latin-1 and Windows-1252 when declared (mail often confuses the two, so both
/// get the Windows punctuation); everything else is read as UTF-8, lossily.
fn decode_charset(bytes: &[u8], content_type: Option<&str>) -> String {
    let latin1 = content_type.is_some_and(|c| {
        c.to_ascii_lowercase().split(';').any(|p| {
            p.trim().strip_prefix("charset=").is_some_and(|v| {
                matches!(
                    v.trim_matches(['"', '\'']),
                    "iso-8859-1" | "latin1" | "l1" | "windows-1252" | "cp1252"
                )
            })
        })
    });
    if latin1 {
        bytes.iter().map(|&b| windows_char(b)).collect()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn windows_char(b: u8) -> char {
    match b {
        0x80 => '€',
        0x85 => '…',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x99 => '™',
        _ => b as char,
    }
}

/// An element whose content the reader never sees.
fn is_hidden(el: &Element) -> bool {
    if matches!(
        el.name(),
        "head"
            | "script"
            | "style"
            | "title"
            | "template"
            | "noscript"
            | "iframe"
            | "noframes"
            | "noembed"
    ) || el.attr("hidden").is_some()
    {
        return true;
    }
    el.attr("style").is_some_and(|style| {
        let style: String = style.chars().filter(|c| !c.is_whitespace()).collect();
        style.to_ascii_lowercase().split(';').any(|d| {
            matches!(
                d.trim_end_matches("!important"),
                "display:none" | "visibility:hidden" | "opacity:0"
            )
        })
    })
}

fn is_paragraph(name: &str) -> bool {
    matches!(name, "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn is_block(name: &str) -> bool {
    is_paragraph(name)
        || matches!(
            name,
            "address"
                | "article"
                | "aside"
                | "blockquote"
                | "div"
                | "footer"
                | "header"
                | "hr"
                | "li"
                | "nav"
                | "ol"
                | "pre"
                | "section"
                | "table"
                | "tr"
                | "ul"
        )
}

fn line_break(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn space(out: &mut String) {
    if !out.is_empty() && !out.ends_with([' ', '\n']) {
        out.push(' ');
    }
}

/// Append a text node with its runs of whitespace collapsed to one space.
fn push_collapsed(out: &mut String, text: &str) {
    if text.starts_with(char::is_whitespace) {
        space(out);
    }
    for (i, word) in text.split_whitespace().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(word);
    }
    if text.ends_with(char::is_whitespace) {
        space(out);
    }
}

/// Visible text of an HTML body, one line per block; link text is kept, link
/// targets are not. Walks with its own stack so deep nesting cannot overflow.
pub(super) fn html_to_text(html: &str) -> String {
    let doc = Html::parse_document(html);
    let mut out = String::new();
    let mut pre = 0usize;
    // (node, leaving it)
    let mut stack = vec![(doc.tree.root(), false)];
    while let Some((node, leaving)) = stack.pop() {
        match node.value() {
            Node::Text(text) if pre > 0 => out.push_str(text),
            Node::Text(text) => push_collapsed(&mut out, text),
            Node::Element(el) => {
                let name = el.name();
                if leaving {
                    if is_block(name) {
                        line_break(&mut out);
                    }
                    if is_paragraph(name) {
                        out.push('\n');
                    }
                    if matches!(name, "td" | "th") {
                        space(&mut out);
                    }
                    if name == "pre" {
                        pre -= 1;
                    }
                    continue;
                }
                if is_hidden(el) {
                    continue;
                }
                if name == "br" {
                    out.push('\n');
                } else if is_block(name) {
                    line_break(&mut out);
                }
                if name == "pre" {
                    pre += 1;
                }
                stack.push((node, true));
            }
            _ => {}
        }
        let mut child = node.last_child();
        while let Some(c) = child {
            stack.push((c, false));
            child = c.prev_sibling();
        }
    }
    out
}

/// How many lines, from the first one, make up an "On … wrote:" attribution.
fn attribution_lines(lines: &[&str]) -> Option<usize> {
    static RE: OnceLock<Regex> = OnceLock::new();
    // A year, a time or an address is required, so prose does not match.
    let re = RE.get_or_init(|| {
        Regex::new(r"^On .{0,300}?(\d{4}|\d{1,2}:\d{2}|@).{0,300}wrote:$").unwrap()
    });
    // Checked first: the regex is slow on long lines that cannot match.
    let is_match = |s: &str| s.len() <= 3000 && s.ends_with("wrote:") && re.is_match(s);
    let first = lines.first()?.trim_end();
    if !first.starts_with("On ") {
        return None;
    }
    if is_match(first) {
        return Some(1);
    }
    // Mail clients wrap a long attribution inside the address.
    let joined = format!("{first} {}", lines.get(1)?.trim_end());
    (joined.contains('@') && is_match(&joined)).then_some(2)
}

/// Drop quoted replies and the signature where the marker is unambiguous. Text
/// that would end up empty is returned whole.
fn strip_quoted(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line == "-- " {
            break;
        }
        if let Some(n) = attribution_lines(&lines[i..]) {
            // With `> ` quoting, answers written between the quotes survive.
            let next = lines[i + n..].iter().find(|l| !l.trim().is_empty());
            if next.is_some_and(|l| l.starts_with('>')) {
                i += n;
                continue;
            }
            break;
        }
        if !(line == ">" || line.starts_with("> ") || line.starts_with(">>")) {
            kept.push(line);
        }
        i += 1;
    }
    let out = kept.join("\n");
    if out.trim().is_empty() {
        text.to_string()
    } else {
        out
    }
}

/// Trim line ends and keep at most one blank line in a row.
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut blank = false;
    for line in text.lines().map(str::trim_end) {
        if line.is_empty() {
            blank = true;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank { "\n\n" } else { "\n" });
        }
        blank = false;
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::URL_SAFE.encode(bytes)
    }

    fn part(mime: &str, text: &str) -> Value {
        json!({"mimeType": mime, "filename": "", "body": {"data": b64(text.as_bytes())}})
    }

    fn multi(mime: &str, parts: Vec<Value>) -> Value {
        json!({"mimeType": mime, "parts": parts, "body": {"size": 0}})
    }

    #[test]
    fn nested_multipart_prefers_plain_text_and_skips_attachments() {
        let mut attached = part("text/plain", "attached notes");
        attached["filename"] = json!("notes.txt");
        let payload = multi(
            "multipart/mixed",
            vec![
                multi(
                    "multipart/alternative",
                    vec![
                        part("text/plain", "Plain body"),
                        multi(
                            "multipart/related",
                            vec![part("text/html", "<p>HTML body</p>")],
                        ),
                    ],
                ),
                attached,
                part("image/png", "binary"),
                part("text/plain", "List footer"),
            ],
        );
        assert_eq!(
            body_text(&payload).as_deref(),
            Some("Plain body\n\nList footer")
        );
    }

    #[test]
    fn html_only_mail_becomes_text_with_link_text_kept() {
        let payload = multi(
            "multipart/alternative",
            vec![
                part("text/plain", "  \n"),
                part(
                    "text/html",
                    "<html><head><title>T</title></head><body><h1>Hi</h1>\
                     <div>Read   <a href=\"https://x.example/track\">the report</a> today.</div>\
                     <table><tr><td>a</td><td>b</td></tr></table>line<br>next</body></html>",
                ),
            ],
        );
        assert_eq!(
            body_text(&payload).as_deref(),
            Some("Hi\n\nRead the report today.\na b\nline\nnext")
        );
    }

    #[test]
    fn hidden_and_script_content_is_dropped() {
        let html = "<head><style>.a{}</style></head><body><script>steal()</script>\
            <div style=\"DISPLAY : none !important\">hidden one</div>\
            <span style=\"visibility:hidden\">hidden two</span>\
            <p hidden>hidden three</p><div style=\"opacity:0\">hidden four</div>\
            <noscript>no script</noscript><template>tpl</template>\
            <style>p{color:red}</style><div style=\"opacity:0.8\">Visible</div></body>";
        assert_eq!(
            body_text(&part("text/html", html)).as_deref(),
            Some("Visible")
        );
    }

    #[test]
    fn declared_latin_1_and_utf_8_are_decoded_and_others_lossily() {
        let latin = json!({
            "mimeType": "text/plain",
            "headers": [{"name": "content-type", "value": "text/plain; charset=\"ISO-8859-1\""}],
            "body": {"data": b64(b"caf\xe9")}
        });
        assert_eq!(body_text(&latin).as_deref(), Some("café"));
        assert_eq!(
            body_text(&part("text/plain", "naïve")).as_deref(),
            Some("naïve")
        );
        let odd = json!({"mimeType": "text/plain", "body": {"data": b64(b"a\xffb")}});
        assert_eq!(body_text(&odd).as_deref(), Some("a\u{fffd}b"));
    }

    #[test]
    fn broken_base64_and_empty_payloads_have_no_text() {
        let broken = json!({"mimeType": "text/plain", "body": {"data": "@@not base64@@"}});
        assert_eq!(body_text(&broken), None);
        // A broken plain part falls back to the HTML one.
        let payload = multi(
            "multipart/alternative",
            vec![broken, part("text/html", "<p>from html</p>")],
        );
        assert_eq!(body_text(&payload).as_deref(), Some("from html"));
        // A part kept as an attachment (no inline data) is not fetched.
        let remote = json!({"mimeType": "text/plain", "body": {"attachmentId": "x", "size": 9}});
        assert_eq!(body_text(&remote), None);
        assert_eq!(body_text(&Value::Null), None);
    }

    #[test]
    fn oversized_text_is_cut_on_a_character_boundary() {
        let long = "é".repeat(MAX_BODY_CHARS + 50);
        let text = body_text(&part("text/plain", &long)).unwrap();
        assert_eq!(text.chars().count(), MAX_BODY_CHARS);
        let html = format!("<p>{}</p>", "word ".repeat(200_000));
        let text = body_text(&part("text/html", &html)).unwrap();
        assert_eq!(text.chars().count(), MAX_BODY_CHARS);
    }

    #[test]
    fn deeply_nested_html_does_not_overflow_the_stack() {
        let html = format!("{}deep", "<span>".repeat(20_000));
        assert_eq!(
            body_text(&part("text/html", &html)).as_deref(),
            Some("deep")
        );
    }

    #[test]
    fn hostile_mail_is_read_in_reasonable_time() {
        let began = std::time::Instant::now();
        let html = "<span>".repeat(4_000) + &"</div>".repeat(4_000);
        let parts: Vec<Value> = (0..8).map(|_| part("text/html", &html)).collect();
        body_text(&json!({"mimeType": "multipart/mixed", "parts": parts}));
        let line = format!("On {}\n", "a@".repeat(300));
        body_text(&part("text/plain", &line.repeat(16_000)));
        assert!(began.elapsed().as_secs() < 30);
    }

    #[test]
    fn frame_fallback_markup_is_dropped() {
        for tag in ["iframe", "noframes", "noembed"] {
            let html = format!("<p>kept</p><{tag}><p>View <a href=x>online</a></p></{tag}>");
            assert_eq!(
                body_text(&part("text/html", &html)).as_deref(),
                Some("kept"),
                "{tag}"
            );
        }
    }

    #[test]
    fn quoted_replies_and_signatures_are_stripped() {
        let strip = |t: &str| body_text(&part("text/plain", t)).unwrap();
        assert_eq!(
            strip("Sounds good.\r\n\r\nOn Tue, Dec 29, 2026 at 10:00 AM Ada <ada@x.example> wrote:\r\n> Shall we?\r\n"),
            "Sounds good."
        );
        // Wrapped attribution, unprefixed quote: everything after it goes.
        assert_eq!(
            strip("Yes.\nOn Tue, Dec 29, 2026 Ada <\nada@x.example> wrote:\nShall we?"),
            "Yes."
        );
        // Answers between quoted lines stay.
        assert_eq!(
            strip("On 29/12/2026 10:00, Ada wrote:\n> Q1?\nA1\n>\n> Q2?\nA2"),
            "A1\nA2"
        );
        assert_eq!(strip("Body\n-- \nAda\nCEO"), "Body");
        // Not markers.
        let prose = "On page 3 the author wrote:\nkeep me\n--\n>5 is fine";
        assert_eq!(strip(prose), prose);
        // Nothing but a quote is kept rather than blanked.
        assert_eq!(strip("> only a quote"), "> only a quote");
        // The same markers in HTML mail.
        let html = "<div>Done.</div><span>-- </span><br><div>Ada</div>";
        assert_eq!(
            body_text(&part("text/html", html)).as_deref(),
            Some("Done.")
        );
    }

    #[test]
    fn windows_1252_punctuation_is_readable() {
        assert_eq!(
            decode_charset(
                b"It\x92s \x80 5 \xe9",
                Some("text/plain; charset=\"Windows-1252\"")
            ),
            "It’s € 5 é"
        );
    }
}
