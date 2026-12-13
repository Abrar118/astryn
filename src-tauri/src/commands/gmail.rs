//! Gmail unread inbox (read-only): metadata of unread inbox mail, grouped into
//! threads for the Inbox. Sync is incremental through the History API with a
//! full re-read when the history id has expired. `sync_logic` takes the API as
//! a trait so it is testable without a network.

use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use tauri::State;
use time::OffsetDateTime;

use super::google::map_google_err;
use super::{AppState, CmdError};
use crate::db::gmail as mdb;
use crate::google::calendar::format_instant;
use crate::google::client::paginate;
use crate::google::gmail::{self, MailThread, ParsedMail};
use crate::google::{GoogleError, GoogleState};

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GmailInbox {
    pub threads: Vec<MailThread>,
    pub last_synced_at: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GmailSyncSummary {
    pub unread_threads: i64,
    /// True when the sync applied history changes instead of re-reading the inbox.
    pub incremental: bool,
}

/// The Gmail reads one sync makes. A trait so tests can script the answers.
#[allow(async_fn_in_trait)]
pub trait MailApi {
    async fn profile(&self) -> Result<Value, GoogleError>;
    /// Ids of unread inbox messages, newest first, at most `MAX_UNREAD`.
    async fn unread_ids(&self) -> Result<Vec<String>, GoogleError>;
    /// History records after `start` and the mailbox's current history id.
    /// `Gone` when the walk was cut short (a full re-read is needed).
    async fn history(&self, start: &str) -> Result<(Vec<Value>, Option<String>), GoogleError>;
    async fn message(&self, id: &str) -> Result<Value, GoogleError>;
}

impl MailApi for GoogleState {
    async fn profile(&self) -> Result<Value, GoogleError> {
        self.get_json(&gmail::profile_url()).await
    }

    async fn unread_ids(&self) -> Result<Vec<String>, GoogleError> {
        let pages = gmail::MAX_UNREAD / gmail::LIST_PAGE;
        let paged = paginate("messages", pages, |t| async move {
            self.get_json(&gmail::list_url(t.as_deref())).await
        })
        .await?;
        Ok(paged
            .items
            .iter()
            .filter_map(|m| m.get("id").and_then(|i| i.as_str()))
            .take(gmail::MAX_UNREAD)
            .map(str::to_string)
            .collect())
    }

    async fn history(&self, start: &str) -> Result<(Vec<Value>, Option<String>), GoogleError> {
        let latest = std::sync::Mutex::new(None::<String>);
        let paged = paginate("history", gmail::MAX_HISTORY_PAGES, |t| {
            let latest = &latest;
            async move {
                let page = self
                    .get_json(&gmail::history_url(start, t.as_deref()))
                    .await?;
                if let Some(h) = page.get("historyId").and_then(|h| h.as_str()) {
                    *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(h.to_string());
                }
                Ok(page)
            }
        })
        .await?;
        if paged.truncated {
            return Err(GoogleError::Gone);
        }
        let latest = latest.into_inner().unwrap_or_else(|e| e.into_inner());
        Ok((paged.items, latest))
    }

    async fn message(&self, id: &str) -> Result<Value, GoogleError> {
        self.get_json(&gmail::message_url(id)).await
    }
}

/// A message that vanished or can't be read is left out; anything else
/// (network, auth, rate limit, missing scope) fails the sync and keeps the cache.
fn skippable(e: &GoogleError) -> bool {
    matches!(
        e,
        GoogleError::NotFound | GoogleError::Malformed | GoogleError::Api(_)
    )
}

/// Read one message's metadata. `Ok(None)` when it is gone or unreadable.
async fn read_one<A: MailApi>(api: &A, id: &str) -> Result<Option<ParsedMail>, CmdError> {
    match api.message(id).await {
        Ok(v) => Ok(gmail::parse_message(&v)),
        Err(e) if skippable(&e) => Ok(None),
        Err(e) => Err(map_google_err(e)),
    }
}

/// Bring the cache up to date: apply the history since the stored id, or read
/// the unread inbox in full when there is none, it expired, or too much changed.
/// A failure leaves the prior cache untouched; a generation change (sign-out,
/// module disabled mid-flight) discards the result.
pub async fn sync_logic<A: MailApi>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    api: &A,
    now: OffsetDateTime,
) -> Result<GmailSyncSummary, CmdError> {
    let gen0 = generation.load(Ordering::SeqCst);
    let db_err = |_| CmdError::Internal;
    let now_s = format_instant(now);

    let start = crate::db::load_setting(pool, mdb::HISTORY_ID_KEY)
        .await
        .map_err(db_err)?;
    if let Some(start) = start {
        match api.history(&start).await {
            Ok((records, latest)) => {
                let ids = gmail::history_changed_ids(&records);
                if ids.len() <= gmail::MAX_CHANGED {
                    let mut upserts = Vec::new();
                    let mut deletes = Vec::new();
                    for id in ids {
                        match read_one(api, &id).await? {
                            Some(m) if m.unread_inbox => upserts.push(m),
                            _ => deletes.push(id),
                        }
                    }
                    if generation.load(Ordering::SeqCst) != gen0 {
                        return Err(CmdError::WorkspaceChanged);
                    }
                    let history_id = latest.unwrap_or(start);
                    mdb::apply_changes(pool, &upserts, &deletes, &history_id, &now_s)
                        .await
                        .map_err(db_err)?;
                    return Ok(GmailSyncSummary {
                        unread_threads: thread_count(pool).await?,
                        incremental: true,
                    });
                }
            }
            // The stored history id is too old (Gmail keeps about a week).
            Err(GoogleError::NotFound | GoogleError::Gone) => {}
            Err(e) => return Err(map_google_err(e)),
        }
    }

    // The history id is taken before the read, so a change made while reading
    // is replayed by the next incremental sync.
    let profile = api.profile().await.map_err(map_google_err)?;
    let history_id = profile
        .get("historyId")
        .and_then(|h| h.as_str())
        .map(str::to_string);
    let ids = api.unread_ids().await.map_err(map_google_err)?;
    let mut mails = Vec::new();
    for id in ids {
        if let Some(m) = read_one(api, &id).await? {
            if m.unread_inbox {
                mails.push(m);
            }
        }
    }
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    mdb::replace_all(pool, &mails, history_id.as_deref(), &now_s)
        .await
        .map_err(db_err)?;
    Ok(GmailSyncSummary {
        unread_threads: gmail::group_threads(mails).len() as i64,
        incremental: false,
    })
}

async fn thread_count(pool: &SqlitePool) -> Result<i64, CmdError> {
    let mails = mdb::list_mails(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(gmail::group_threads(mails).len() as i64)
}

pub async fn inbox_logic(pool: &SqlitePool) -> Result<GmailInbox, CmdError> {
    let e = |_| CmdError::Internal;
    Ok(GmailInbox {
        threads: gmail::group_threads(mdb::list_mails(pool).await.map_err(e)?),
        last_synced_at: crate::db::load_setting(pool, mdb::SYNCED_AT_KEY)
            .await
            .map_err(e)?,
    })
}

// ---- Tauri commands -------------------------------------------------------

#[tauri::command]
pub async fn sync_gmail(state: State<'_, AppState>) -> Result<GmailSyncSummary, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    let _g = state.google.gmail_lock.lock().await;
    sync_logic(
        &state.pool,
        &state.google.gmail_generation,
        &state.google,
        OffsetDateTime::now_utc(),
    )
    .await
}

#[tauri::command]
pub async fn list_gmail_inbox(state: State<'_, AppState>) -> Result<GmailInbox, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    inbox_logic(&state.pool).await
}

/// The https Gmail link for a thread.
#[tauri::command]
pub async fn gmail_open_link(
    state: State<'_, AppState>,
    thread_id: String,
) -> Result<String, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    gmail::open_url(&thread_id).ok_or(CmdError::InvalidInput)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn now() -> OffsetDateTime {
        crate::google::calendar::parse_instant("2026-12-12T00:00:00Z").unwrap()
    }

    #[derive(Default)]
    struct Fake {
        history_id: &'static str,
        unread: Vec<String>,
        messages: HashMap<String, Result<Value, GoogleError>>,
        history: Option<Result<(Vec<Value>, Option<String>), GoogleError>>,
        calls: Mutex<Vec<String>>,
        bump: Option<Arc<AtomicU64>>,
    }

    impl MailApi for Fake {
        async fn profile(&self) -> Result<Value, GoogleError> {
            self.calls.lock().unwrap().push("profile".into());
            Ok(json!({"historyId": self.history_id}))
        }
        async fn unread_ids(&self) -> Result<Vec<String>, GoogleError> {
            Ok(self.unread.clone())
        }
        async fn history(&self, start: &str) -> Result<(Vec<Value>, Option<String>), GoogleError> {
            self.calls.lock().unwrap().push(format!("history:{start}"));
            self.history.clone().unwrap_or(Err(GoogleError::NotFound))
        }
        async fn message(&self, id: &str) -> Result<Value, GoogleError> {
            if let Some(g) = &self.bump {
                g.fetch_add(1, Ordering::SeqCst);
            }
            self.messages
                .get(id)
                .cloned()
                .unwrap_or(Err(GoogleError::NotFound))
        }
    }

    fn mail(id: &str, thread: &str, labels: &[&str], date: &str) -> Value {
        json!({
            "id": id, "threadId": thread, "labelIds": labels, "snippet": "s",
            "internalDate": date,
            "payload": {"headers": [
                {"name": "From", "value": "Ada <ada@x.example>"},
                {"name": "Subject", "value": format!("subject {id}")}
            ]}
        })
    }

    fn first_sync_fake() -> Fake {
        let mut f = Fake {
            history_id: "100",
            unread: vec!["a1".into(), "b2".into(), "c3".into(), "gone".into()],
            ..Default::default()
        };
        f.messages.insert(
            "a1".into(),
            Ok(mail(
                "a1",
                "t1",
                &["INBOX", "UNREAD", "CATEGORY_UPDATES"],
                "300",
            )),
        );
        f.messages.insert(
            "b2".into(),
            Ok(mail(
                "b2",
                "t1",
                &["INBOX", "UNREAD", "IMPORTANT", "CATEGORY_UPDATES"],
                "400",
            )),
        );
        // Read meanwhile: not part of the unread inbox.
        f.messages
            .insert("c3".into(), Ok(mail("c3", "t3", &["INBOX"], "100")));
        f
    }

    #[tokio::test]
    async fn a_first_sync_reads_the_unread_inbox_and_groups_threads_by_category() {
        let (_d, pool) = pool().await;
        let fake = first_sync_fake();
        let summary = sync_logic(&pool, &AtomicU64::new(0), &fake, now())
            .await
            .unwrap();
        assert_eq!(
            summary,
            GmailSyncSummary {
                unread_threads: 1,
                incremental: false
            }
        );
        let inbox = inbox_logic(&pool).await.unwrap();
        assert_eq!(inbox.threads.len(), 1);
        let t = &inbox.threads[0];
        assert_eq!(
            (t.thread_id.as_str(), t.category.as_str(), t.message_count),
            ("t1", "updates", 2)
        );
        assert_eq!(t.subject, "subject b2");
        assert!(t.important);
        assert_eq!(
            crate::db::load_setting(&pool, mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("100")
        );
        assert!(inbox.last_synced_at.is_some());
    }

    #[tokio::test]
    async fn the_next_sync_applies_history_changes_and_advances_the_history_id() {
        let (_d, pool) = pool().await;
        sync_logic(&pool, &AtomicU64::new(0), &first_sync_fake(), now())
            .await
            .unwrap();

        let mut fake = Fake::default();
        fake.history = Some(Ok((
            vec![
                json!({"labelsRemoved": [{"message": {"id": "a1"}}]}),
                json!({"messagesAdded": [{"message": {"id": "d4"}}], "messagesDeleted": [{"message": {"id": "b2"}}]}),
            ],
            Some("120".to_string()),
        )));
        // a1 was read; d4 is new and unread; b2 no longer exists (NotFound).
        fake.messages
            .insert("a1".into(), Ok(mail("a1", "t1", &["INBOX"], "300")));
        fake.messages.insert(
            "d4".into(),
            Ok(mail(
                "d4",
                "t4",
                &["INBOX", "UNREAD", "CATEGORY_SOCIAL", "STARRED"],
                "500",
            )),
        );
        let summary = sync_logic(&pool, &AtomicU64::new(0), &fake, now())
            .await
            .unwrap();
        assert_eq!(
            summary,
            GmailSyncSummary {
                unread_threads: 1,
                incremental: true
            }
        );
        assert_eq!(fake.calls.lock().unwrap().as_slice(), ["history:100"]);
        let inbox = inbox_logic(&pool).await.unwrap();
        assert_eq!(inbox.threads.len(), 1);
        assert_eq!(
            (
                inbox.threads[0].thread_id.as_str(),
                inbox.threads[0].category.as_str()
            ),
            ("t4", "social")
        );
        assert!(inbox.threads[0].starred);
        assert_eq!(
            crate::db::load_setting(&pool, mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("120")
        );
    }

    #[tokio::test]
    async fn an_expired_history_id_falls_back_to_a_full_read() {
        let (_d, pool) = pool().await;
        sync_logic(&pool, &AtomicU64::new(0), &first_sync_fake(), now())
            .await
            .unwrap();
        // The stored id is 100; the history call 404s (the Fake default).
        let mut fake = first_sync_fake();
        fake.history_id = "900";
        let summary = sync_logic(&pool, &AtomicU64::new(0), &fake, now())
            .await
            .unwrap();
        assert!(!summary.incremental);
        assert_eq!(
            fake.calls.lock().unwrap().as_slice(),
            ["history:100", "profile"]
        );
        assert_eq!(
            crate::db::load_setting(&pool, mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("900")
        );
    }

    #[tokio::test]
    async fn too_many_changes_or_a_failed_history_call_behave_safely() {
        let (_d, pool) = pool().await;
        sync_logic(&pool, &AtomicU64::new(0), &first_sync_fake(), now())
            .await
            .unwrap();
        // A truncated history walk (Gone) means a full re-read.
        let mut fake = first_sync_fake();
        fake.history = Some(Err(GoogleError::Gone));
        assert!(
            !sync_logic(&pool, &AtomicU64::new(0), &fake, now())
                .await
                .unwrap()
                .incremental
        );
        // An auth failure aborts and keeps the cache.
        let mut fake = first_sync_fake();
        fake.history = Some(Err(GoogleError::Auth));
        let res = sync_logic(&pool, &AtomicU64::new(0), &fake, now()).await;
        assert!(matches!(res, Err(CmdError::GoogleAuth)));
        assert_eq!(inbox_logic(&pool).await.unwrap().threads.len(), 1);
    }

    #[tokio::test]
    async fn a_generation_change_discards_the_sync() {
        let (_d, pool) = pool().await;
        let generation = Arc::new(AtomicU64::new(0));
        let mut fake = first_sync_fake();
        fake.bump = Some(generation.clone());
        let res = sync_logic(&pool, &generation, &fake, now()).await;
        assert!(matches!(res, Err(CmdError::WorkspaceChanged)));
        assert!(inbox_logic(&pool).await.unwrap().threads.is_empty());
    }

    #[test]
    fn only_vanished_or_odd_messages_are_skipped() {
        assert!(skippable(&GoogleError::NotFound));
        assert!(skippable(&GoogleError::Malformed));
        assert!(!skippable(&GoogleError::Forbidden));
        assert!(!skippable(&GoogleError::Auth));
        assert!(!skippable(&GoogleError::RateLimited(None)));
    }
}
