//! The assistant's label and archive tools. Labels are added and removed at
//! once (they are easy to undo); archiving waits for the owner's approval.

use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::google::{gmail, gmail_send, scopes, GoogleError};
use crate::modules::ModuleId;

const INVALID_ARGS: &str = "Invalid arguments.";
const DB_MSG: &str = "Internal error.";
const RECONNECT_MSG: &str =
    "Sign in to that Google account again in Settings to let Astryn change mail.";
pub(crate) const MAY_HAVE_ARCHIVED_MSG: &str = "Some mail may not have been archived. Check Gmail.";
const MAX_THREADS: usize = 50;
const MAX_LABELS: usize = 5;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LabelArgs {
    pub account_id: String,
    pub thread_ids: Vec<String>,
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveArgs {
    pub account_id: String,
    pub thread_ids: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thread {
    pub id: String,
    pub from: String,
    pub subject: String,
}

/// What the approval card shows, and exactly what an approval archives.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Archive {
    pub account_id: String,
    pub account: String,
    pub threads: Vec<Thread>,
}

fn check_threads(ids: &[&str]) -> Result<(), String> {
    if ids.is_empty() || ids.len() > MAX_THREADS || !ids.iter().all(|id| gmail::valid_id(id)) {
        return Err(INVALID_ARGS.to_string());
    }
    Ok(())
}

impl Archive {
    pub fn check(&self) -> Result<(), String> {
        let ids: Vec<&str> = self.threads.iter().map(|t| t.id.as_str()).collect();
        check_threads(&ids)
    }

    pub fn summary(&self) -> String {
        match self.threads.as_slice() {
            [one] => format!(
                "Archive \"{}\" from {} in {}",
                one.subject, one.from, self.account
            ),
            many => format!("Archive {} mail threads in {}", many.len(), self.account),
        }
    }
}

/// The address of a connected account that may be changed.
async fn writable(pool: &SqlitePool, account_id: &str) -> Result<String, String> {
    let account = crate::db::google::load_account(pool, account_id)
        .await
        .map_err(|_| DB_MSG.to_string())?
        .filter(|a| a.services.contains(&ModuleId::Gmail))
        .ok_or_else(|| "That Gmail account isn't connected.".to_string())?;
    if !account.scopes.iter().any(|s| s == scopes::GMAIL_MODIFY) {
        return Err(RECONNECT_MSG.to_string());
    }
    account.email.ok_or_else(|| DB_MSG.to_string())
}

/// Looks up what each thread is, so the card can name it.
pub async fn draft_archive(pool: &SqlitePool, args: &Value) -> Result<Archive, String> {
    let args: ArchiveArgs =
        serde_json::from_value(args.clone()).map_err(|_| INVALID_ARGS.to_string())?;
    let ids: Vec<&str> = args.thread_ids.iter().map(String::as_str).collect();
    check_threads(&ids)?;
    let account = writable(pool, &args.account_id).await?;
    let mut threads: Vec<Thread> = Vec::new();
    for id in ids {
        if threads.iter().any(|t| t.id == id) {
            continue;
        }
        let found: Option<(String, String)> = sqlx::query_as(
            "SELECT COALESCE(from_name, from_addr, ''), subject FROM gmail_messages
             WHERE account_id = ?1 AND thread_id = ?2 AND in_inbox = 1
             ORDER BY date_ms DESC LIMIT 1",
        )
        .bind(&args.account_id)
        .bind(id)
        .fetch_optional(pool)
        .await
        .map_err(|_| DB_MSG.to_string())?;
        let (from, subject) = found.ok_or_else(|| {
            "One of those threads isn't in the inbox. Read the inbox again.".to_string()
        })?;
        threads.push(Thread {
            id: id.to_string(),
            from: crate::assistant::triage::clean_line_max(&from, 80),
            subject: crate::assistant::triage::clean_line_max(&subject, 120),
        });
    }
    Ok(Archive {
        account_id: args.account_id,
        account,
        threads,
    })
}

/// Takes the approved threads out of the inbox, once.
pub(crate) async fn run_archive<F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    send: F,
) -> Result<String, String>
where
    F: Fn(String, Value) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    let archive: Archive =
        serde_json::from_value(args.clone()).map_err(|_| INVALID_ARGS.to_string())?;
    archive.check()?;
    writable(pool, &archive.account_id).await?;
    let total = archive.threads.len();
    for (done, thread) in archive.threads.iter().enumerate() {
        let body = json!({ "removeLabelIds": ["INBOX"] });
        if let Err(e) = send(gmail_send::modify_url(&thread.id), body).await {
            let why = match e {
                GoogleError::Network | GoogleError::Server | GoogleError::Malformed => {
                    MAY_HAVE_ARCHIVED_MSG.to_string()
                }
                GoogleError::Forbidden => RECONNECT_MSG.to_string(),
                e => crate::commands::google::map_google_err(e).to_string(),
            };
            return Err(format!("Archived {done} of {total}. {why}"));
        }
        // The next sync confirms it; this keeps lists right until then.
        let _ = sqlx::query(
            "UPDATE gmail_messages SET in_inbox = 0 WHERE account_id = ?1 AND thread_id = ?2",
        )
        .bind(&archive.account_id)
        .bind(&thread.id)
        .execute(pool)
        .await;
    }
    Ok(format!("Archived {total}."))
}

/// The id of each named label. Only the owner's own labels: never Inbox, Trash,
/// Spam or the other built-in ones.
fn label_ids(listed: &Value, names: &[String]) -> Result<Vec<String>, String> {
    names
        .iter()
        .map(|name| {
            listed["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|l| l["type"] == "user")
                .find(|l| {
                    l["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(name.trim()))
                })
                .and_then(|l| l["id"].as_str())
                .map(str::to_string)
                .ok_or_else(|| {
                    format!("There is no label named \"{name}\". Only existing labels can be used.")
                })
        })
        .collect()
}

/// Adds and removes the owner's labels on threads. `call` gets a URL, or posts
/// to it when given a body.
pub(crate) async fn run_label<F, Fut>(
    pool: &SqlitePool,
    args: &Value,
    call: F,
) -> Result<String, String>
where
    F: Fn(String, Option<Value>) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    let args: LabelArgs =
        serde_json::from_value(args.clone()).map_err(|_| INVALID_ARGS.to_string())?;
    let ids: Vec<&str> = args.thread_ids.iter().map(String::as_str).collect();
    check_threads(&ids)?;
    let changes = args.add.len() + args.remove.len();
    if changes == 0 || changes > MAX_LABELS {
        return Err(INVALID_ARGS.to_string());
    }
    writable(pool, &args.account_id).await?;
    let failed = |e: GoogleError| match e {
        GoogleError::Forbidden => RECONNECT_MSG.to_string(),
        e => crate::commands::google::map_google_err(e).to_string(),
    };
    let listed = call(gmail_send::labels_url(), None).await.map_err(failed)?;
    let body = json!({
        "addLabelIds": label_ids(&listed, &args.add)?,
        "removeLabelIds": label_ids(&listed, &args.remove)?,
    });
    for (done, id) in ids.iter().enumerate() {
        call(gmail_send::modify_url(id), Some(body.clone()))
            .await
            .map_err(|e| format!("Changed {done} of {}. {}", ids.len(), failed(e)))?;
    }
    Ok(format!("Labels changed on {} threads.", ids.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    async fn setup() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        crate::db::google::upsert_account(
            &pool,
            "a1",
            Some("me@gmail.com"),
            &[scopes::GMAIL_MODIFY.to_string()],
            "2027-01-02T10:00:00Z",
        )
        .await
        .unwrap();
        crate::db::google::assign_service(&pool, "a1", ModuleId::Gmail)
            .await
            .unwrap();
        for id in ["t1", "t2"] {
            sqlx::query(
                "INSERT INTO gmail_messages
                   (account_id, id, thread_id, from_addr, subject, snippet, date_ms, category, in_inbox)
                 VALUES ('a1', ?1, ?1, 'ann@x.example', 'Hello', '', 1, 'primary', 1)",
            )
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }
        (dir, pool)
    }

    #[tokio::test]
    async fn archiving_removes_only_the_inbox_label_and_stops_on_a_failure() {
        let (_dir, pool) = setup().await;
        let args = json!({ "accountId": "a1", "threadIds": ["t1", "t2", "t1"] });
        let archive = draft_archive(&pool, &args).await.unwrap();
        assert_eq!(archive.summary(), "Archive 2 mail threads in me@gmail.com");
        let payload = serde_json::to_value(&archive).unwrap();

        let sent = Mutex::new(Vec::new());
        let err = run_archive(&pool, &payload, |url, body| {
            sent.lock().unwrap().push((url, body));
            let n = sent.lock().unwrap().len();
            async move {
                if n == 1 {
                    Ok(Value::Null)
                } else {
                    Err(GoogleError::Network)
                }
            }
        })
        .await
        .unwrap_err();
        assert_eq!(err, format!("Archived 1 of 2. {MAY_HAVE_ARCHIVED_MSG}"));
        let sent = sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].1, json!({ "removeLabelIds": ["INBOX"] }));

        // Archived mail is no longer offered.
        assert!(draft_archive(&pool, &args).await.is_err());
    }

    #[tokio::test]
    async fn only_the_owners_labels_can_be_changed() {
        let (_dir, pool) = setup().await;
        let listed = json!({ "labels": [
            { "id": "INBOX", "name": "INBOX", "type": "system" },
            { "id": "Label_1", "name": "Bills", "type": "user" }
        ] });
        let posted = Mutex::new(Vec::new());
        let call = |url: String, body: Option<Value>| {
            if let Some(body) = &body {
                posted.lock().unwrap().push((url, body.clone()));
            }
            let listed = listed.clone();
            async move { Ok(listed) }
        };
        for name in ["INBOX", "TRASH", "Nope"] {
            let args = json!({ "accountId": "a1", "threadIds": ["t1"], "remove": [name] });
            assert!(run_label(&pool, &args, call).await.is_err(), "{name}");
        }
        assert!(posted.lock().unwrap().is_empty());
        let args = json!({ "accountId": "a1", "threadIds": ["t1"], "add": ["bills"] });
        run_label(&pool, &args, call).await.unwrap();
        assert_eq!(
            posted.lock().unwrap()[0].1,
            json!({ "addLabelIds": ["Label_1"], "removeLabelIds": [] })
        );
    }
}
