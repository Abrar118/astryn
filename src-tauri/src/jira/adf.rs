//! Atlassian Document Format (the JSON Jira uses for descriptions and
//! comments) to Markdown. Unknown nodes degrade to their text, never fail.

use serde_json::{json, Value};

/// Convert plain text into an Atlassian Document Format document of plain-text
/// paragraphs. Blank lines start a new paragraph; single line breaks become
/// `hardBreak` nodes. No mentions, links, or marks are created.
pub fn plain_text_to_adf(text: &str) -> Value {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs: Vec<Value> = Vec::new();
    let mut current: Vec<&str> = Vec::new();

    let flush = |lines: &mut Vec<&str>, out: &mut Vec<Value>| {
        if lines.is_empty() {
            return;
        }
        let mut content: Vec<Value> = Vec::with_capacity(lines.len() * 2 - 1);
        for (i, line) in lines.drain(..).enumerate() {
            if i > 0 {
                content.push(json!({ "type": "hardBreak" }));
            }
            content.push(json!({ "type": "text", "text": line }));
        }
        out.push(json!({ "type": "paragraph", "content": content }));
    };

    for line in normalized.lines() {
        if line.trim().is_empty() {
            flush(&mut current, &mut paragraphs);
        } else {
            current.push(line);
        }
    }
    flush(&mut current, &mut paragraphs);

    json!({
        "type": "doc",
        "version": 1,
        "content": paragraphs,
    })
}

/// Convert an ADF document (or a plain string) to Markdown.
pub fn adf_to_markdown(doc: &Value) -> String {
    match doc {
        Value::String(s) => s.trim().to_string(),
        Value::Object(_) => blocks(children(doc), "\n\n").trim().to_string(),
        _ => String::new(),
    }
}

fn children(node: &Value) -> &[Value] {
    node.get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn kind(node: &Value) -> &str {
    node.get("type").and_then(Value::as_str).unwrap_or("")
}

fn attr<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node.get("attrs")?.get(key)?.as_str()
}

fn blocks(nodes: &[Value], sep: &str) -> String {
    nodes
        .iter()
        .map(block)
        .filter(|b| !b.trim().is_empty())
        .collect::<Vec<_>>()
        .join(sep)
}

fn block(node: &Value) -> String {
    match kind(node) {
        "paragraph" => inline(children(node)),
        "heading" => {
            let level = node
                .get("attrs")
                .and_then(|a| a.get("level"))
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6) as usize;
            format!("{} {}", "#".repeat(level), inline(children(node)))
        }
        "bulletList" => children(node)
            .iter()
            .map(|item| list_item("- ", item))
            .collect::<Vec<_>>()
            .join("\n"),
        "orderedList" => {
            let start = node
                .get("attrs")
                .and_then(|a| a.get("order"))
                .and_then(Value::as_u64)
                .unwrap_or(1);
            children(node)
                .iter()
                .enumerate()
                .map(|(i, item)| list_item(&format!("{}. ", start + i as u64), item))
                .collect::<Vec<_>>()
                .join("\n")
        }
        "taskList" => children(node)
            .iter()
            .map(|item| {
                let done = attr(item, "state") == Some("DONE");
                list_item(if done { "- [x] " } else { "- [ ] " }, item)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        "codeBlock" => {
            let lang = attr(node, "language").unwrap_or("");
            let text: String = children(node)
                .iter()
                .filter_map(|n| n.get("text").and_then(Value::as_str))
                .collect();
            format!("```{lang}\n{}\n```", text.trim_end_matches('\n'))
        }
        "blockquote" | "panel" => quote(&blocks(children(node), "\n\n")),
        "rule" => "---".to_string(),
        "table" => table(node),
        // Attachments and embeds carry no text to show.
        "media" | "mediaSingle" | "mediaGroup" | "mediaInline" => String::new(),
        _ => {
            if node.get("text").is_some() || is_inline(node) {
                inline(std::slice::from_ref(node))
            } else {
                blocks(children(node), "\n\n")
            }
        }
    }
}

fn is_inline(node: &Value) -> bool {
    matches!(
        kind(node),
        "text" | "hardBreak" | "mention" | "emoji" | "inlineCard" | "status" | "date"
    )
}

/// One list item: its first line carries the marker, the rest are indented under it.
fn list_item(marker: &str, item: &Value) -> String {
    let body = item
        .get("content")
        .and_then(Value::as_array)
        .map(|nodes| {
            // Task items hold inline nodes directly; list items hold blocks.
            if nodes.iter().any(is_inline) {
                inline(nodes)
            } else {
                blocks(nodes, "\n")
            }
        })
        .unwrap_or_default();
    let pad = " ".repeat(marker.len());
    let mut lines = body.lines();
    let first = lines.next().unwrap_or("");
    let mut out = format!("{marker}{first}");
    for line in lines {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&pad);
            out.push_str(line);
        }
    }
    out
}

fn quote(inner: &str) -> String {
    inner
        .lines()
        .map(|l| {
            if l.is_empty() {
                ">".to_string()
            } else {
                format!("> {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn table(node: &Value) -> String {
    let rows: Vec<Vec<String>> = children(node)
        .iter()
        .map(|row| {
            children(row)
                .iter()
                .map(|cell| {
                    blocks(children(cell), " ")
                        .replace('|', "\\|")
                        .replace('\n', " ")
                })
                .collect()
        })
        .collect();
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }
    let line = |cells: &[String]| {
        let padded: Vec<&str> = (0..width)
            .map(|i| cells.get(i).map(String::as_str).unwrap_or(""))
            .collect();
        format!("| {} |", padded.join(" | "))
    };
    let mut out = vec![line(&rows[0])];
    out.push(format!("|{}|", vec![" --- "; width].join("|")));
    out.extend(rows[1..].iter().map(|r| line(r)));
    out.join("\n")
}

fn inline(nodes: &[Value]) -> String {
    nodes.iter().map(inline_node).collect()
}

fn inline_node(node: &Value) -> String {
    match kind(node) {
        "text" => marked(
            node.get("text").and_then(Value::as_str).unwrap_or(""),
            node.get("marks").and_then(Value::as_array),
        ),
        "hardBreak" => "  \n".to_string(),
        "mention" => {
            let text = attr(node, "text").unwrap_or("someone");
            if text.starts_with('@') {
                text.to_string()
            } else {
                format!("@{text}")
            }
        }
        "emoji" => attr(node, "text")
            .or_else(|| attr(node, "shortName"))
            .unwrap_or("")
            .to_string(),
        "inlineCard" => attr(node, "url")
            .map(|u| format!("[{u}]({u})"))
            .unwrap_or_default(),
        "status" => attr(node, "text").unwrap_or("").to_string(),
        "date" => node
            .get("attrs")
            .and_then(|a| a.get("timestamp"))
            .and_then(|t| {
                t.as_str()
                    .and_then(|s| s.parse::<i64>().ok())
                    .or(t.as_i64())
            })
            .and_then(|ms| time::OffsetDateTime::from_unix_timestamp(ms / 1000).ok())
            .map(|d| d.date().to_string())
            .unwrap_or_default(),
        _ => match node.get("text").and_then(Value::as_str) {
            Some(t) => t.to_string(),
            None => inline(children(node)),
        },
    }
}

/// Wrap `text` in its marks. Whitespace stays outside the markers, which
/// Markdown requires for them to take effect.
fn marked(text: &str, marks: Option<&Vec<Value>>) -> String {
    let core = text.trim();
    if core.is_empty() {
        return text.to_string();
    }
    let lead = &text[..text.len() - text.trim_start().len()];
    let trail = &text[text.trim_end().len()..];
    let mut out = core.to_string();
    for mark in marks.into_iter().flatten() {
        out = match kind(mark) {
            "code" => format!("`{out}`"),
            "strong" => format!("**{out}**"),
            "em" => format!("*{out}*"),
            "strike" => format!("~~{out}~~"),
            "link" => match attr(mark, "href") {
                Some(href) => format!("[{out}]({href})"),
                None => out,
            },
            // underline, text colour, sub/superscript: no Markdown equivalent.
            _ => out,
        };
    }
    format!("{lead}{out}{trail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Value {
        json!({"type": "text", "text": t})
    }

    fn para(nodes: Vec<Value>) -> Value {
        json!({"type": "paragraph", "content": nodes})
    }

    #[test]
    fn paragraphs_headings_and_marks() {
        let doc = json!({"type": "doc", "version": 1, "content": [
            {"type": "heading", "attrs": {"level": 2}, "content": [text("Plan")]},
            para(vec![
                text("Do "),
                json!({"type": "text", "text": "this", "marks": [{"type": "strong"}]}),
                text(" and "),
                json!({"type": "text", "text": "that ", "marks": [{"type": "em"}, {"type": "code"}]}),
                json!({"type": "text", "text": "docs", "marks": [{"type": "link", "attrs": {"href": "https://x.test/a"}}]}),
                json!({"type": "hardBreak"}),
                json!({"type": "mention", "attrs": {"id": "1", "text": "@Ada"}}),
            ]),
        ]});
        assert_eq!(
            adf_to_markdown(&doc),
            "## Plan\n\nDo **this** and `*that*` [docs](https://x.test/a)  \n@Ada"
        );
    }

    #[test]
    fn lists_nest_and_tasks_show_state() {
        let doc = json!({"type": "doc", "content": [
            {"type": "bulletList", "content": [
                {"type": "listItem", "content": [
                    para(vec![text("one")]),
                    {"type": "orderedList", "attrs": {"order": 3}, "content": [
                        {"type": "listItem", "content": [para(vec![text("deep")])]}
                    ]}
                ]},
                {"type": "listItem", "content": [para(vec![text("two")])]}
            ]},
            {"type": "taskList", "content": [
                {"type": "taskItem", "attrs": {"state": "DONE"}, "content": [text("shipped")]},
                {"type": "taskItem", "attrs": {"state": "TODO"}, "content": [text("next")]}
            ]}
        ]});
        assert_eq!(
            adf_to_markdown(&doc),
            "- one\n  3. deep\n- two\n\n- [x] shipped\n- [ ] next"
        );
    }

    #[test]
    fn code_blocks_quotes_rules_and_tables() {
        let doc = json!({"type": "doc", "content": [
            {"type": "codeBlock", "attrs": {"language": "rust"}, "content": [text("let a = 1;\n")]},
            {"type": "blockquote", "content": [para(vec![text("quoted")])]},
            {"type": "rule"},
            {"type": "table", "content": [
                {"type": "tableRow", "content": [
                    {"type": "tableHeader", "content": [para(vec![text("A")])]},
                    {"type": "tableHeader", "content": [para(vec![text("B")])]}
                ]},
                {"type": "tableRow", "content": [
                    {"type": "tableCell", "content": [para(vec![text("1|2")])]},
                    {"type": "tableCell", "content": [para(vec![text("3")])]}
                ]}
            ]}
        ]});
        assert_eq!(
            adf_to_markdown(&doc),
            "```rust\nlet a = 1;\n```\n\n> quoted\n\n---\n\n| A | B |\n| --- | --- |\n| 1\\|2 | 3 |"
        );
    }

    #[test]
    fn unknown_nodes_fall_back_to_their_text() {
        let doc = json!({"type": "doc", "content": [
            {"type": "expand", "attrs": {"title": "More"}, "content": [para(vec![text("hidden detail")])]},
            {"type": "mediaSingle", "content": [{"type": "media", "attrs": {"id": "x"}}]},
            para(vec![
                json!({"type": "futureInline", "content": [text("kept")]}),
                json!({"type": "status", "attrs": {"text": "DONE"}}),
            ]),
        ]});
        assert_eq!(adf_to_markdown(&doc), "hidden detail\n\nkeptDONE");
        assert_eq!(adf_to_markdown(&json!("plain")), "plain");
        assert_eq!(adf_to_markdown(&json!(null)), "");
    }

    #[test]
    fn plain_text_to_adf_builds_paragraphs_and_hard_breaks() {
        assert_eq!(
            plain_text_to_adf("Line one\nLine two\r\n\r\nSecond para\n   \n\nThird"),
            json!({
                "type": "doc",
                "version": 1,
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": "Line one" },
                            { "type": "hardBreak" },
                            { "type": "text", "text": "Line two" }
                        ]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": "Second para" }
                        ]
                    },
                    {
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": "Third" }
                        ]
                    }
                ]
            })
        );
    }

    #[test]
    fn plain_text_to_adf_keeps_mentions_and_markup_plain() {
        let input = "Hi @alice, see [docs](https://example.com) and https://x.test **bold**";
        assert_eq!(
            plain_text_to_adf(input),
            json!({
                "type": "doc",
                "version": 1,
                "content": [
                    {
                        "type": "paragraph",
                        "content": [
                            { "type": "text", "text": input }
                        ]
                    }
                ]
            })
        );
    }
}
