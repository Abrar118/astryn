//! Sending one approved Google Chat message.

use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::chat::{valid_id, API};
use super::GoogleError;

pub const MAX_TEXT: usize = 4000;
pub const MAY_HAVE_BEEN_SENT_MSG: &str = "May have been sent. Check the conversation.";

/// What the card shows, and exactly what an approval sends.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Message {
    pub account_id: String,
    pub space_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// The conversation's name, for the card.
    pub conversation: String,
    pub text: String,
}

impl Message {
    pub fn check(&self) -> Result<(), String> {
        let bad = || "Invalid arguments.".to_string();
        if !valid_id(&self.space_id)
            || self.thread_id.as_deref().is_some_and(|t| !valid_id(t))
            || self.conversation.trim().is_empty()
        {
            return Err(bad());
        }
        if self.text.trim().is_empty() || self.text.chars().count() > MAX_TEXT {
            return Err(format!("The message must be 1 to {MAX_TEXT} characters."));
        }
        // Chat turns this markup into a ping; the card would not make that plain.
        if self.text.contains("<users/") {
            return Err("Messages can't mention people or everyone.".to_string());
        }
        Ok(())
    }

    pub fn url(&self) -> String {
        let base = format!("{API}/spaces/{}/messages", self.space_id);
        match self.thread_id {
            // Fail rather than start a new thread the owner did not see.
            Some(_) => format!("{base}?messageReplyOption=REPLY_MESSAGE_OR_FAIL"),
            None => base,
        }
    }

    pub fn body(&self) -> Value {
        match &self.thread_id {
            Some(thread) => json!({
                "text": self.text,
                "thread": { "name": format!("spaces/{}/threads/{thread}", self.space_id) }
            }),
            None => json!({ "text": self.text }),
        }
    }

    /// Posts once. An unclear failure is never tried again.
    pub async fn send<F, Fut>(&self, post: F) -> Result<String, String>
    where
        F: FnOnce(String, Value) -> Fut,
        Fut: Future<Output = Result<Value, GoogleError>>,
    {
        self.check()?;
        match post(self.url(), self.body()).await {
            Ok(_) => Ok(format!("Sent to {}.", self.conversation)),
            Err(GoogleError::Network | GoogleError::Server | GoogleError::Malformed) => {
                Err(MAY_HAVE_BEEN_SENT_MSG.to_string())
            }
            Err(GoogleError::Forbidden) => Err(
                "Sign in to that Google account again in Settings to let Astryn send messages."
                    .to_string(),
            ),
            Err(e) => Err(crate::commands::google::map_google_err(e).to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn message() -> Message {
        Message {
            account_id: "a1".into(),
            space_id: "AAA".into(),
            thread_id: Some("T1".into()),
            conversation: "Team".into(),
            text: "On my way".into(),
        }
    }

    #[tokio::test]
    async fn an_unclear_failure_is_reported_and_not_retried() {
        let calls = AtomicUsize::new(0);
        let err = message()
            .send(|url, body| {
                calls.fetch_add(1, Ordering::SeqCst);
                assert!(
                    url.ends_with("/spaces/AAA/messages?messageReplyOption=REPLY_MESSAGE_OR_FAIL")
                );
                assert_eq!(body["thread"]["name"], "spaces/AAA/threads/T1");
                std::future::ready(Err(GoogleError::Network))
            })
            .await
            .unwrap_err();
        assert_eq!(err, MAY_HAVE_BEEN_SENT_MSG);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn bad_ids_long_text_and_mentions_are_refused() {
        for change in [
            |m: &mut Message| m.space_id = "../x".into(),
            |m: &mut Message| m.thread_id = Some("a/b".into()),
            |m: &mut Message| m.text = "x".repeat(MAX_TEXT + 1),
            |m: &mut Message| m.text = "hi <users/all>".into(),
        ] {
            let mut bad = message();
            change(&mut bad);
            assert!(bad.check().is_err());
        }
        assert!(message().check().is_ok());
    }
}
