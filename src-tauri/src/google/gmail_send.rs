//! Writing an email: who it goes to, how a reply joins its thread, and the
//! bytes Gmail is handed. No I/O here.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use mail_builder::headers::address::Address;
use mail_builder::MessageBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::gmail::{parse_from, part_header, valid_id};

const API: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const MAX_RECIPIENTS: usize = 30;
pub const MAX_SUBJECT_CHARS: usize = 300;
pub const MAX_BODY_CHARS: usize = 20_000;
const MAX_REFERENCES: usize = 20;

/// One email, exactly as the owner approves it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Outgoing {
    pub account_id: String,
    pub from: String,
    pub to: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cc: Vec<String>,
    pub subject: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
    /// Something the owner should see before approving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// A header value with a line break could add headers of its own.
fn one_line(value: &str) -> bool {
    !value.chars().any(char::is_control)
}

/// `Name <a@b.example>` or a bare address, split into a name and an address.
fn recipient(raw: &str) -> Result<(Option<String>, String), String> {
    let bad = || format!("\"{}\" isn't an email address.", raw.escape_debug());
    if !one_line(raw) {
        return Err(bad());
    }
    let (name, address) = parse_from(raw);
    let address = address.ok_or_else(bad)?;
    if !crate::assistant::tools::is_valid_email(&address) {
        return Err(bad());
    }
    Ok((name, address))
}

impl Outgoing {
    pub fn check(&self) -> Result<(), String> {
        if !crate::google::valid_account_id(&self.account_id) {
            return Err("Invalid account.".to_string());
        }
        recipient(&self.from)?;
        if self.to.is_empty() {
            return Err("Give at least one recipient.".to_string());
        }
        if self.to.len() + self.cc.len() > MAX_RECIPIENTS {
            return Err("An email can have at most 30 recipients.".to_string());
        }
        for one in self.to.iter().chain(&self.cc) {
            recipient(one)?;
        }
        if !one_line(&self.subject) || self.subject.chars().count() > MAX_SUBJECT_CHARS {
            return Err("The subject must be one line of at most 300 characters.".to_string());
        }
        if self.body.trim().is_empty() || self.body.chars().count() > MAX_BODY_CHARS {
            return Err("The text must be 1 to 20,000 characters.".to_string());
        }
        if self.thread_id.as_deref().is_some_and(|t| !valid_id(t)) {
            return Err("Invalid thread.".to_string());
        }
        if !self
            .references
            .iter()
            .chain(&self.in_reply_to)
            .all(|r| one_line(r))
        {
            return Err("Invalid reply headers.".to_string());
        }
        Ok(())
    }

    /// The body of the `messages.send` call.
    pub fn send_body(&self) -> Result<Value, String> {
        self.check()?;
        let list = |all: &[String]| -> Result<Address<'static>, String> {
            let parsed: Vec<Address<'static>> = all
                .iter()
                .map(|one| {
                    recipient(one).map(|(name, address)| Address::new_address(name, address))
                })
                .collect::<Result<_, _>>()?;
            Ok(Address::new_list(parsed))
        };
        let bare = |id: &String| id.trim().trim_matches(['<', '>']).to_string();
        let (name, address) = recipient(&self.from)?;
        let mut message = MessageBuilder::new()
            .from(Address::new_address(name, address))
            .to(list(&self.to)?)
            .subject(self.subject.clone())
            .text_body(self.body.clone());
        if !self.cc.is_empty() {
            message = message.cc(list(&self.cc)?);
        }
        if let Some(id) = &self.in_reply_to {
            message = message.in_reply_to(bare(id));
        }
        if !self.references.is_empty() {
            message = message.references(self.references.iter().map(bare).collect::<Vec<_>>());
        }
        let bytes = message
            .write_to_vec()
            .map_err(|_| "Couldn't write the email.".to_string())?;
        let mut body = json!({ "raw": URL_SAFE_NO_PAD.encode(bytes) });
        if let Some(thread) = &self.thread_id {
            body["threadId"] = json!(thread);
        }
        Ok(body)
    }
}

pub fn send_url() -> String {
    format!("{API}/messages/send")
}

pub fn modify_url(thread_id: &str) -> String {
    format!("{API}/threads/{thread_id}/modify")
}

pub fn labels_url() -> String {
    format!("{API}/labels")
}

pub fn thread_url(thread_id: &str) -> String {
    format!("{API}/threads/{thread_id}?format=full")
}

fn header<'a>(message: &'a Value, name: &str) -> Option<&'a str> {
    part_header(message.get("payload")?, name)
}

/// The people on a header, as the sender wrote them, without broken entries.
fn people(raw: &str) -> Vec<String> {
    let mut quoted = false;
    raw.split(|c: char| {
        if c == '"' {
            quoted = !quoted;
        }
        c == ',' && !quoted
    })
    .map(|one| one.trim().to_string())
    .filter(|one| recipient(one).is_ok())
    .collect()
}

fn address_of(one: &str) -> String {
    recipient(one)
        .map(|(_, a)| a.to_ascii_lowercase())
        .unwrap_or_default()
}

fn has_label(message: &Value, label: &str) -> bool {
    message["labelIds"]
        .as_array()
        .is_some_and(|l| l.iter().any(|x| x == label))
}

/// A reply to a thread from `own`. Every address comes from the mail's headers,
/// never from its text.
pub fn reply(
    thread: &Value,
    account_id: &str,
    own: &str,
    body: &str,
    all: bool,
) -> Result<Outgoing, String> {
    let messages: Vec<&Value> = thread["messages"]
        .as_array()
        .map(|m| m.iter().filter(|m| !has_label(m, "DRAFT")).collect())
        .unwrap_or_default();
    // The newest message from someone else; failing that, the newest.
    let original = messages
        .iter()
        .rev()
        .find(|m| !has_label(m, "SENT"))
        .or_else(|| messages.last())
        .ok_or_else(|| "That thread has no message to reply to.".to_string())?;
    let mine = has_label(original, "SENT");
    let from = header(original, "From").map(people).unwrap_or_default();
    let reply_to = header(original, "Reply-To").map(people).unwrap_or_default();
    let to_header = header(original, "To").map(people).unwrap_or_default();
    let cc_header = header(original, "Cc").map(people).unwrap_or_default();

    let mut to = if mine {
        to_header.clone()
    } else if reply_to.is_empty() {
        from.clone()
    } else {
        reply_to.clone()
    };
    let mut cc = if !all {
        Vec::new()
    } else if mine {
        cc_header
    } else {
        to_header.into_iter().chain(cc_header).collect()
    };
    let mut seen = vec![own.to_ascii_lowercase()];
    for list in [&mut to, &mut cc] {
        list.retain(|one| {
            let address = address_of(one);
            let fresh = !seen.contains(&address);
            seen.push(address);
            fresh
        });
    }
    let warning = match (from.first(), reply_to.first()) {
        (Some(from), Some(other)) if !mine && address_of(from) != address_of(other) => {
            Some(format!("Replies go to {other}, not to the sender {from}."))
        }
        _ => None,
    };

    let subject = header(original, "Subject").unwrap_or("").trim();
    let subject: String = if subject.to_ascii_lowercase().starts_with("re:") {
        subject.to_string()
    } else {
        format!("Re: {subject}")
    }
    .chars()
    .filter(|c| !c.is_control())
    .take(MAX_SUBJECT_CHARS)
    .collect();
    let id = header(original, "Message-ID").map(|s| s.trim().to_string());
    let mut references: Vec<String> = header(original, "References")
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect();
    references.extend(id.clone());
    let start = references.len().saturating_sub(MAX_REFERENCES);

    Ok(Outgoing {
        account_id: account_id.to_string(),
        from: own.to_string(),
        to,
        cc,
        subject,
        body: body.to_string(),
        thread_id: thread["id"].as_str().map(str::to_string),
        in_reply_to: id,
        references: references.split_off(start),
        warning,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail() -> Outgoing {
        Outgoing {
            account_id: "a1".into(),
            from: "me@x.example".into(),
            to: vec!["রহিম <rahim@y.example>".into()],
            subject: "সভার সময়".into(),
            body: "কাল ১০টায়।".into(),
            ..Outgoing::default()
        }
    }

    fn decoded(body: &Value) -> String {
        let bytes = URL_SAFE_NO_PAD
            .decode(body["raw"].as_str().unwrap())
            .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn bangla_subjects_and_names_are_encoded() {
        let raw = decoded(&mail().send_body().unwrap());
        assert!(raw.contains("=?utf-8?"), "{raw}");
        assert!(raw.contains("rahim@y.example"));
        assert!(raw
            .lines()
            .filter(|l| l.starts_with("Subject:") || l.starts_with("To:"))
            .all(|l| l.is_ascii()));
    }

    #[test]
    fn a_line_break_cannot_add_a_header() {
        let mut bad = mail();
        bad.subject = "Hi\r\nBcc: evil@z.example".into();
        assert!(bad.send_body().is_err());
        bad = mail();
        bad.to = vec!["a@y.example\nBcc: evil@z.example".into()];
        assert!(bad.send_body().is_err());
        bad = mail();
        bad.references = vec!["<a>\r\nBcc: evil@z.example".into()];
        assert!(bad.send_body().is_err());
    }

    fn thread(headers: &[(&str, &str)], labels: &[&str]) -> Value {
        let headers: Vec<Value> = headers
            .iter()
            .map(|(n, v)| json!({ "name": n, "value": v }))
            .collect();
        json!({ "id": "t1", "messages": [{ "labelIds": labels, "payload": { "headers": headers } }] })
    }

    #[test]
    fn reply_all_leaves_out_your_own_address_and_keeps_the_thread() {
        let t = thread(
            &[
                ("From", "Ann <ann@y.example>"),
                ("To", "ME@x.example, bob@y.example"),
                ("Cc", "\"Roy, C\" <c@y.example>, ann@y.example"),
                ("Subject", "Plan"),
                ("Message-ID", "<m2@y>"),
                ("References", "<m1@y>"),
            ],
            &["INBOX"],
        );
        let out = reply(&t, "a1", "me@x.example", "ok", true).unwrap();
        assert_eq!(out.to, ["Ann <ann@y.example>"]);
        assert_eq!(out.cc, ["bob@y.example", "\"Roy, C\" <c@y.example>"]);
        assert_eq!(out.subject, "Re: Plan");
        assert_eq!(out.thread_id.as_deref(), Some("t1"));
        assert_eq!(out.references, ["<m1@y>", "<m2@y>"]);
        assert_eq!(out.warning, None);
        let raw = decoded(&out.send_body().unwrap());
        assert!(raw.contains("In-Reply-To: <m2@y>"), "{raw}");

        assert!(reply(&t, "a1", "me@x.example", "ok", false)
            .unwrap()
            .cc
            .is_empty());
    }

    #[test]
    fn a_different_reply_to_is_used_and_pointed_out() {
        let t = thread(
            &[
                ("From", "ann@y.example"),
                ("Reply-To", "other@z.example"),
                ("Subject", "Re: x"),
            ],
            &["INBOX"],
        );
        let out = reply(&t, "a1", "me@x.example", "ok", false).unwrap();
        assert_eq!(out.to, ["other@z.example"]);
        assert!(out.warning.unwrap().contains("ann@y.example"));
        assert_eq!(out.subject, "Re: x");
    }
}
