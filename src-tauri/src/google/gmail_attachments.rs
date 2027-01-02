//! Attachments: listing them, and the text of the kinds that can be read.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::Serialize;
use serde_json::Value;

const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
pub const MAX_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 12_000;

pub const NO_PDF_TEXT_MSG: &str = "This PDF has no text to read. It may be a scan.";
pub const TOO_BIG_MSG: &str = "Only attachments up to 10 MB can be read.";
pub const UNREADABLE_MSG: &str = "Only text, CSV, HTML and PDF attachments can be read for now.";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub message_id: String,
    /// Counts from 1 within its message.
    pub number: usize,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    #[serde(skip)]
    pub attachment_id: Option<String>,
    #[serde(skip)]
    data: Option<String>,
}

fn walk(part: &Value, message_id: &str, out: &mut Vec<Attachment>) {
    let name = part["filename"].as_str().unwrap_or("");
    if !name.is_empty() {
        let number = out.iter().filter(|a| a.message_id == message_id).count() + 1;
        out.push(Attachment {
            message_id: message_id.to_string(),
            number,
            name: name.to_string(),
            mime_type: part["mimeType"].as_str().unwrap_or("").to_ascii_lowercase(),
            size: part["body"]["size"].as_u64().unwrap_or(0),
            attachment_id: part["body"]["attachmentId"].as_str().map(str::to_string),
            data: part["body"]["data"].as_str().map(str::to_string),
        });
    }
    if let Some(parts) = part["parts"].as_array() {
        for child in parts {
            walk(child, message_id, out);
        }
    }
}

/// The attachments of one message.
pub fn of_message(message: &Value) -> Vec<Attachment> {
    let mut out = Vec::new();
    if let Some(id) = message["id"].as_str() {
        walk(&message["payload"], id, &mut out);
    }
    out
}

pub fn message_url(message_id: &str) -> String {
    format!("{API}/messages/{message_id}?format=full")
}

/// Attachment ids are long; they are only ever put in a path after this check.
pub fn attachment_url(message_id: &str, attachment_id: &str) -> Option<String> {
    let safe = attachment_id.len() <= 2_000
        && !attachment_id.is_empty()
        && attachment_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    safe.then(|| format!("{API}/messages/{message_id}/attachments/{attachment_id}"))
}

pub fn decode(data: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(data.trim_end_matches('=')).ok()
}

impl Attachment {
    /// The bytes, when Gmail sent them with the message itself.
    pub fn inline_bytes(&self) -> Option<Vec<u8>> {
        self.data.as_deref().and_then(decode)
    }

    fn kind(&self) -> Option<Kind> {
        let ending = self
            .name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        match (self.mime_type.as_str(), ending.as_str()) {
            ("application/pdf", _) | (_, "pdf") => Some(Kind::Pdf),
            ("text/html", _) | (_, "html" | "htm") => Some(Kind::Html),
            (mime, _) if mime.starts_with("text/") => Some(Kind::Text),
            (_, "txt" | "csv" | "md") => Some(Kind::Text),
            _ => None,
        }
    }

    pub fn readable(&self) -> Result<(), String> {
        if self.size > MAX_ATTACHMENT_BYTES {
            return Err(TOO_BIG_MSG.to_string());
        }
        self.kind()
            .map(|_| ())
            .ok_or_else(|| UNREADABLE_MSG.to_string())
    }

    /// The text of the file's bytes, cut to what fits in the chat. Blocking.
    pub fn text(&self, bytes: &[u8]) -> Result<String, String> {
        if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
            return Err(TOO_BIG_MSG.to_string());
        }
        let text = match self.kind().ok_or_else(|| UNREADABLE_MSG.to_string())? {
            Kind::Text => String::from_utf8_lossy(bytes).into_owned(),
            Kind::Html => super::gmail_body::html_to_text(&String::from_utf8_lossy(bytes)),
            Kind::Pdf => pdf_text(bytes)?,
        };
        let mut text = text.trim().to_string();
        if let Some((at, _)) = text.char_indices().nth(MAX_TEXT_CHARS) {
            text.truncate(at);
            text.push_str("\n[cut]");
        }
        Ok(text)
    }
}

enum Kind {
    Text,
    Html,
    Pdf,
}

fn pdf_text(bytes: &[u8]) -> Result<String, String> {
    let unreadable = "That PDF couldn't be read.";
    // A broken file must not take the app down.
    std::panic::catch_unwind(|| {
        let doc = lopdf::Document::load_mem(bytes).map_err(|_| unreadable.to_string())?;
        let mut out = String::new();
        for page in doc.get_pages().keys() {
            if let Ok(text) = doc.extract_text(&[*page]) {
                out.push_str(&text);
            }
            if out.len() > MAX_TEXT_CHARS * 4 {
                break;
            }
        }
        if out.trim().is_empty() {
            return Err(NO_PDF_TEXT_MSG.to_string());
        }
        Ok(out)
    })
    .unwrap_or_else(|_| Err(unreadable.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::content::{Content, Operation};
    use lopdf::{dictionary, Document, Object, Stream};
    use serde_json::json;

    fn pdf(text: Option<&str>) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(
            dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" },
        );
        let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font_id } });
        let operations = match text {
            Some(text) => vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![100.into(), 600.into()]),
                Operation::new("Tj", vec![Object::string_literal(text)]),
                Operation::new("ET", vec![]),
            ],
            None => Vec::new(),
        };
        let content = doc.add_object(Stream::new(
            dictionary! {},
            Content { operations }.encode().unwrap(),
        ));
        let page = doc.add_object(
            dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => content },
        );
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
                "Resources" => resources, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    fn named(name: &str, mime: &str, size: u64) -> Attachment {
        of_message(&json!({ "id": "m1", "payload": { "parts": [
            { "filename": name, "mimeType": mime, "body": { "size": size, "attachmentId": "A_b-1" } }
        ] } }))
        .remove(0)
    }

    #[test]
    fn pdf_text_is_read_and_a_scan_says_it_has_none() {
        let a = named("r.pdf", "application/pdf", 10);
        assert!(a
            .text(&pdf(Some("Invoice total")))
            .unwrap()
            .contains("Invoice total"));
        assert_eq!(a.text(&pdf(None)).unwrap_err(), NO_PDF_TEXT_MSG);
        assert!(a.text(b"not a pdf").is_err());
    }

    #[test]
    fn only_small_text_files_are_read() {
        assert!(named("a.csv", "text/csv", 10).readable().is_ok());
        assert_eq!(
            named("a.docx", "application/vnd.ms-word", 10)
                .readable()
                .unwrap_err(),
            UNREADABLE_MSG
        );
        assert_eq!(
            named("a.txt", "text/plain", MAX_ATTACHMENT_BYTES + 1)
                .readable()
                .unwrap_err(),
            TOO_BIG_MSG
        );
        assert_eq!(attachment_url("m1", "../x"), None);
        let html = named("a.html", "text/html", 10);
        assert_eq!(
            html.text(b"<p>Hi <b>there</b></p><script>x()</script>")
                .unwrap(),
            "Hi there"
        );
    }
}
