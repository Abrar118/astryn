//! Gmail (read-only): each account's last 30 days of inbox and sent mail with
//! its text, the unread inbox threads for the Inbox, one thread's text and the
//! unanswered threads. Sync runs across accounts in parallel (incremental
//! through the History API with a batched catch-up when reading many messages
//! or when the history id expires); one account failing never stops or wipes
//! the others.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use futures_util::future::join_all;
use futures_util::stream::{self, StreamExt};
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use tauri::State;
use time::{Duration, OffsetDateTime};

use super::google::{map_google_err, AccountSyncResult};
use super::{AppState, CmdError};
use crate::db::gmail as mdb;
use crate::db::google as gdb;
use crate::google::calendar::format_instant;
use crate::google::client::paginate;
use crate::google::gmail::{self, MailThread, ParsedMail};
use crate::google::{valid_account_id, GoogleAccountHandle, GoogleError};
use crate::modules::ModuleId;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GmailInbox {
    pub threads: Vec<MailThread>,
    pub last_synced_at: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GmailCatchUpInfo {
    pub account_id: String,
    pub email: Option<String>,
    pub remaining: usize,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GmailSyncSummary {
    pub unread_threads: i64,
    /// True when every synced account applied history changes instead of a full read.
    pub incremental: bool,
    pub accounts: Vec<AccountSyncResult>,
    /// Accounts that still have unread catch-up messages left to fetch.
    pub catching_up: Vec<GmailCatchUpInfo>,
    /// True when at least one account hit a rate limit before reading any message.
    pub rate_limited: bool,
}

/// Outcome of syncing one account's Gmail cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountOutcome {
    pub incremental: bool,
    pub remaining: usize,
    pub rate_limited: bool,
}

/// One cached message of a thread (`GmailMessage` in TS).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMessage {
    pub id: String,
    pub from_name: Option<String>,
    pub from_addr: Option<String>,
    pub to_addrs: Vec<String>,
    pub cc_addrs: Vec<String>,
    pub subject: String,
    pub snippet: String,
    pub date_ms: i64,
    pub body_text: Option<String>,
    pub unread: bool,
    pub sent: bool,
}

/// Messages read at once.
const PARALLEL_READS: usize = 4;

/// The Gmail reads one sync makes for one account. A trait so tests can script the answers.
#[allow(async_fn_in_trait)]
pub trait MailApi {
    async fn profile(&self) -> Result<Value, GoogleError>;
    /// Ids of recent inbox and sent messages, newest first, at most `MAX_MESSAGES`.
    async fn recent_ids(&self) -> Result<Vec<String>, GoogleError>;
    /// History records after `start` and the mailbox's current history id.
    /// `Gone` when the walk was cut short (a full re-read is needed).
    async fn history(&self, start: &str) -> Result<(Vec<Value>, Option<String>), GoogleError>;
    async fn message(&self, id: &str) -> Result<Value, GoogleError>;
}

impl MailApi for GoogleAccountHandle {
    async fn profile(&self) -> Result<Value, GoogleError> {
        self.get_json(&gmail::profile_url()).await
    }

    async fn recent_ids(&self) -> Result<Vec<String>, GoogleError> {
        let pages = gmail::MAX_MESSAGES / gmail::LIST_PAGE;
        let paged = paginate("messages", pages, |t| async move {
            self.get_json(&gmail::list_url(t.as_deref())).await
        })
        .await?;
        Ok(paged
            .items
            .iter()
            .filter_map(|m| m.get("id").and_then(|i| i.as_str()))
            .take(gmail::MAX_MESSAGES)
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
/// (network, auth, rate limit, missing scope) fails that account's sync and keeps its cache.
fn skippable(e: &GoogleError) -> bool {
    matches!(
        e,
        GoogleError::NotFound | GoogleError::Malformed | GoogleError::Api(_)
    )
}

/// Read one message. `Ok(None)` when it is gone or unreadable.
async fn read_one<A: MailApi>(api: &A, id: &str) -> Result<Option<ParsedMail>, CmdError> {
    match api.message(id).await {
        // Hostile HTML can take a while to parse: keep it off the async threads.
        Ok(v) => tokio::task::spawn_blocking(move || gmail::parse_message(&v))
            .await
            .map_err(|_| CmdError::Internal),
        Err(e) if skippable(&e) => Ok(None),
        Err(e) => Err(map_google_err(e)),
    }
}

struct ReadBatch {
    done: Vec<(String, Option<ParsedMail>)>,
    stopped: Option<CmdError>,
}

/// Read `ids`, a few at a time and in order. Stops once the generation changes
/// or an error occurs, returning every message read before the stopping item.
async fn read_partial<A: MailApi>(
    api: &A,
    ids: Vec<String>,
    generation: &AtomicU64,
    gen0: u64,
) -> ReadBatch {
    let stop = AtomicBool::new(false);
    let mut s = stream::iter(ids.into_iter().map(|id| {
        let stop = &stop;
        async move {
            if stop.load(Ordering::SeqCst) {
                return (id, Err(CmdError::Internal));
            }
            if generation.load(Ordering::SeqCst) != gen0 {
                return (id, Err(CmdError::WorkspaceChanged));
            }
            let res = read_one(api, &id).await;
            if res.is_err() {
                stop.store(true, Ordering::SeqCst);
            }
            (id, res)
        }
    }))
    .buffered(PARALLEL_READS);

    let mut done = Vec::new();
    let mut stopped = None;
    while let Some((id, res)) = s.next().await {
        match res {
            Ok(mail) => done.push((id, mail)),
            Err(err) => {
                stopped = Some(err);
                break;
            }
        }
    }
    ReadBatch { done, stopped }
}

fn epoch_ms(at: OffsetDateTime) -> i64 {
    (at.unix_timestamp_nanos() / 1_000_000) as i64
}

/// Read up to `MAX_READS_PER_SYNC` ids from `catch_up` and commit everything
/// handled in one transaction. Rate limits keep all messages read so far; other
/// errors also persist what was read before returning the error.
#[allow(clippy::too_many_arguments)]
async fn run_catch_up_batch<A: MailApi>(
    pool: &SqlitePool,
    account_id: &str,
    generation: &AtomicU64,
    gen0: u64,
    api: &A,
    catch_up: mdb::CatchUp,
    cutoff: i64,
    now_s: &str,
    save_when_empty: bool,
    incremental: bool,
) -> Result<AccountOutcome, CmdError> {
    let db_err = |_| CmdError::Internal;
    let take = catch_up.ids.len().min(gmail::MAX_READS_PER_SYNC);
    let batch_ids: Vec<String> = catch_up.ids[..take].to_vec();
    let tail_ids = &catch_up.ids[take..];

    let read = read_partial(api, batch_ids, generation, gen0).await;
    if matches!(read.stopped, Some(CmdError::WorkspaceChanged))
        || generation.load(Ordering::SeqCst) != gen0
    {
        return Err(CmdError::WorkspaceChanged);
    }

    let handled: HashSet<&str> = read.done.iter().map(|(id, _)| id.as_str()).collect();
    let mut remaining_ids: Vec<String> = catch_up.ids[..take]
        .iter()
        .filter(|id| !handled.contains(id.as_str()))
        .cloned()
        .collect();
    remaining_ids.extend_from_slice(tail_ids);

    let mut upserts = Vec::new();
    let mut deletes = Vec::new();
    for (id, mail) in read.done {
        match mail {
            Some(m) if m.keeps(cutoff) => upserts.push(m),
            _ => deletes.push(id),
        }
    }

    let wrote_any = !upserts.is_empty() || !deletes.is_empty();
    if wrote_any || remaining_ids.is_empty() || save_when_empty {
        mdb::apply_catch_up_batch(
            pool,
            account_id,
            &upserts,
            &deletes,
            catch_up.history_id.as_deref(),
            &remaining_ids,
            cutoff,
            now_s,
        )
        .await
        .map_err(db_err)?;
    }

    let remaining = remaining_ids.len();
    match read.stopped {
        None => Ok(AccountOutcome {
            incremental: incremental && remaining == 0,
            remaining,
            rate_limited: false,
        }),
        Some(CmdError::RateLimited) => Ok(AccountOutcome {
            incremental: false,
            remaining: if wrote_any || save_when_empty {
                remaining
            } else {
                0
            },
            rate_limited: !wrote_any,
        }),
        Some(err) => Err(err),
    }
}

/// Bring one account's Gmail cache up to date. A failure persists any messages
/// already read and leaves the rest of that account's prior cache untouched; a
/// generation change discards the result.
pub async fn sync_account_logic<A: MailApi>(
    pool: &SqlitePool,
    account_id: &str,
    generation: &AtomicU64,
    api: &A,
    now: OffsetDateTime,
) -> Result<AccountOutcome, CmdError> {
    let gen0 = generation.load(Ordering::SeqCst);
    sync_account_logic_with_gen(pool, account_id, generation, gen0, api, now).await
}

async fn sync_account_logic_with_gen<A: MailApi>(
    pool: &SqlitePool,
    account_id: &str,
    generation: &AtomicU64,
    gen0: u64,
    api: &A,
    now: OffsetDateTime,
) -> Result<AccountOutcome, CmdError> {
    let db_err = |_| CmdError::Internal;
    let now_s = format_instant(now);
    let cutoff = epoch_ms(now - Duration::days(gmail::SYNC_DAYS));

    // a. Resume a saved catch-up before checking history again.
    if let Some(catch_up) = mdb::load_catch_up(pool, account_id).await.map_err(db_err)? {
        return run_catch_up_batch(
            pool, account_id, generation, gen0, api, catch_up, cutoff, &now_s, true, false,
        )
        .await;
    }

    // b. No catch-up, history id known: incremental sync.
    let start = gdb::load_sync_value(pool, account_id, mdb::HISTORY_ID_KEY)
        .await
        .map_err(db_err)?;
    if let Some(start) = start {
        match api.history(&start).await {
            Ok((records, latest)) => {
                let ids = gmail::history_changed_ids(&records);
                if ids.len() <= gmail::MAX_CHANGED {
                    let history_id = Some(latest.unwrap_or(start));
                    if ids.len() > gmail::MAX_READS_PER_SYNC {
                        if generation.load(Ordering::SeqCst) != gen0 {
                            return Err(CmdError::WorkspaceChanged);
                        }
                        let catch_up = mdb::CatchUp { history_id, ids };
                        mdb::save_catch_up(pool, account_id, &catch_up)
                            .await
                            .map_err(db_err)?;
                        return run_catch_up_batch(
                            pool, account_id, generation, gen0, api, catch_up, cutoff, &now_s,
                            true, false,
                        )
                        .await;
                    }
                    let catch_up = mdb::CatchUp { history_id, ids };
                    return run_catch_up_batch(
                        pool, account_id, generation, gen0, api, catch_up, cutoff, &now_s, false,
                        true,
                    )
                    .await;
                }
            }
            // The stored history id is too old (Gmail keeps about a week).
            Err(GoogleError::NotFound | GoogleError::Gone) => {}
            Err(e) => return Err(map_google_err(e)),
        }
    }

    // c. No history id, expired, or too many changes: take profile historyId
    // before reading so any change made during catch-up is replayed later.
    let profile = api.profile().await.map_err(map_google_err)?;
    let history_id = profile
        .get("historyId")
        .and_then(|h| h.as_str())
        .map(str::to_string);
    let ids = api.recent_ids().await.map_err(map_google_err)?;
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    if ids.is_empty() {
        mdb::replace_all(pool, account_id, &[], history_id.as_deref(), &now_s)
            .await
            .map_err(db_err)?;
        return Ok(AccountOutcome {
            incremental: false,
            remaining: 0,
            rate_limited: false,
        });
    }
    let catch_up = mdb::CatchUp {
        history_id,
        ids: ids.clone(),
    };
    mdb::start_catch_up(pool, account_id, &ids, &catch_up)
        .await
        .map_err(db_err)?;
    run_catch_up_batch(
        pool, account_id, generation, gen0, api, catch_up, cutoff, &now_s, true, false,
    )
    .await
}

/// Sync every Gmail-assigned account at the same time (Google's quota is per
/// user). One failing account never stops or wipes the others.
pub async fn sync_all_logic<A, F>(
    pool: &SqlitePool,
    generation: &AtomicU64,
    now: OffsetDateTime,
    api_for: F,
) -> Result<GmailSyncSummary, CmdError>
where
    A: MailApi,
    F: Fn(&str) -> A,
{
    let gen0 = generation.load(Ordering::SeqCst);
    let assigned = gdb::accounts_for_service(pool, ModuleId::Gmail)
        .await
        .map_err(|_| CmdError::Internal)?;
    let mut all_incremental = !assigned.is_empty();

    let jobs = assigned.into_iter().map(|acct| {
        let api = api_for(&acct.id);
        async move {
            if generation.load(Ordering::SeqCst) != gen0 {
                return (acct, Err(CmdError::WorkspaceChanged));
            }
            let res =
                sync_account_logic_with_gen(pool, &acct.id, generation, gen0, &api, now).await;
            (acct, res)
        }
    });
    let outcomes = join_all(jobs).await;
    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }

    let mut results = Vec::with_capacity(outcomes.len());
    let mut catching_up = Vec::new();
    let mut rate_limited = false;
    for (acct, res) in outcomes {
        match res {
            Ok(out) => {
                all_incremental &= out.incremental;
                if out.remaining > 0 {
                    catching_up.push(GmailCatchUpInfo {
                        account_id: acct.id.clone(),
                        email: acct.email.clone(),
                        remaining: out.remaining,
                    });
                }
                rate_limited |= out.rate_limited;
                results.push(AccountSyncResult::ok(acct.id, acct.email));
            }
            Err(CmdError::WorkspaceChanged) => return Err(CmdError::WorkspaceChanged),
            Err(err) => {
                all_incremental = false;
                results.push(AccountSyncResult::err(acct.id, acct.email, &err));
            }
        }
    }
    Ok(GmailSyncSummary {
        unread_threads: thread_count(pool).await?,
        incremental: all_incremental,
        accounts: results,
        catching_up,
        rate_limited,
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
        last_synced_at: gdb::latest_sync_value(pool, mdb::SYNCED_AT_KEY)
            .await
            .map_err(e)?,
    })
}

pub async fn thread_logic(
    pool: &SqlitePool,
    account_id: &str,
    thread_id: &str,
) -> Result<Vec<MailMessage>, CmdError> {
    if !valid_account_id(account_id) || !gmail::valid_id(thread_id) {
        return Err(CmdError::InvalidInput);
    }
    let mails = mdb::load_thread(pool, account_id, thread_id)
        .await
        .map_err(|_| CmdError::Internal)?;
    let list = |s: String| {
        s.split(',')
            .filter(|a| !a.is_empty())
            .map(str::to_string)
            .collect()
    };
    Ok(mails
        .into_iter()
        .map(|m| MailMessage {
            id: m.id,
            from_name: m.from_name,
            from_addr: m.from_addr,
            to_addrs: list(m.to_addrs),
            cc_addrs: list(m.cc_addrs),
            subject: m.subject,
            snippet: m.snippet,
            date_ms: m.date_ms,
            body_text: m.body_text,
            unread: m.unread,
            sent: m.sent,
        })
        .collect())
}

pub async fn unanswered_logic(
    pool: &SqlitePool,
    now: OffsetDateTime,
) -> Result<Vec<MailThread>, CmdError> {
    let mails = mdb::list_cached(pool)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok(gmail::unanswered_threads(mails, epoch_ms(now)))
}

pub async fn open_link_logic(
    pool: &SqlitePool,
    account_id: &str,
    thread_id: &str,
) -> Result<String, CmdError> {
    if !valid_account_id(account_id) || !gmail::valid_id(thread_id) {
        return Err(CmdError::InvalidInput);
    }
    let acct = gdb::load_account(pool, account_id)
        .await
        .map_err(|_| CmdError::Internal)?
        .ok_or(CmdError::InvalidInput)?;
    gmail::open_url(thread_id, acct.email.as_deref()).ok_or(CmdError::InvalidInput)
}

// ---- Tauri commands -------------------------------------------------------

#[tauri::command]
pub async fn sync_gmail(state: State<'_, AppState>) -> Result<GmailSyncSummary, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    let _g = state.google.gmail_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::Gmail)?;
    let g = &state.google;
    sync_all_logic(
        &state.pool,
        &g.gmail_generation,
        OffsetDateTime::now_utc(),
        |aid| g.account(aid),
    )
    .await
}

#[tauri::command]
pub async fn list_gmail_inbox(state: State<'_, AppState>) -> Result<GmailInbox, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    inbox_logic(&state.pool).await
}

/// The cached messages of one thread, oldest first, with their plain text.
#[tauri::command]
pub async fn get_gmail_thread(
    state: State<'_, AppState>,
    account_id: String,
    thread_id: String,
) -> Result<Vec<MailMessage>, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    thread_logic(&state.pool, &account_id, &thread_id).await
}

/// Threads sent to the owner that are still waiting for an answer.
#[tauri::command]
pub async fn list_unanswered_mail(state: State<'_, AppState>) -> Result<Vec<MailThread>, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    unanswered_logic(&state.pool, OffsetDateTime::now_utc()).await
}

/// The https Gmail link for a thread, opened under the owning account via `authuser=<email>`.
#[tauri::command]
pub async fn gmail_open_link(
    state: State<'_, AppState>,
    account_id: String,
    thread_id: String,
) -> Result<String, CmdError> {
    state.require(crate::modules::ModuleId::Gmail)?;
    open_link_logic(&state.pool, &account_id, &thread_id).await
}

impl MailApi for std::sync::Arc<GoogleAccountHandle> {
    async fn profile(&self) -> Result<Value, GoogleError> {
        (**self).profile().await
    }
    async fn recent_ids(&self) -> Result<Vec<String>, GoogleError> {
        (**self).recent_ids().await
    }
    async fn history(&self, start: &str) -> Result<(Vec<Value>, Option<String>), GoogleError> {
        (**self).history(start).await
    }
    async fn message(&self, id: &str) -> Result<Value, GoogleError> {
        (**self).message(id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::google::SyncErrorKind;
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

    async fn seed_gmail_account(pool: &SqlitePool, id: &str, email: &str) {
        gdb::upsert_account(pool, id, Some(email), &[], "2026-12-01T00:00:00Z")
            .await
            .unwrap();
        gdb::assign_service(pool, id, ModuleId::Gmail)
            .await
            .unwrap();
    }

    fn now() -> OffsetDateTime {
        crate::google::calendar::parse_instant("2026-12-12T00:00:00Z").unwrap()
    }

    /// `internalDate` for a message received `offset` ms into two days ago.
    fn at(offset: &str) -> String {
        (epoch_ms(now() - Duration::days(2)) + offset.parse::<i64>().unwrap()).to_string()
    }

    #[derive(Clone, Default)]
    struct Fake {
        fail_profile: Option<GoogleError>,
        history_id: &'static str,
        recent: Vec<String>,
        messages: HashMap<String, Result<Value, GoogleError>>,
        history: Option<Result<(Vec<Value>, Option<String>), GoogleError>>,
        calls: Arc<Mutex<Vec<String>>>,
        bump: Option<Arc<AtomicU64>>,
    }

    impl MailApi for Fake {
        async fn profile(&self) -> Result<Value, GoogleError> {
            self.calls.lock().unwrap().push("profile".into());
            if let Some(err) = &self.fail_profile {
                return Err(err.clone());
            }
            Ok(json!({"historyId": self.history_id}))
        }
        async fn recent_ids(&self) -> Result<Vec<String>, GoogleError> {
            Ok(self.recent.clone())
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
            "internalDate": at(date),
            "payload": {"headers": [
                {"name": "From", "value": "Ada <ada@x.example>"},
                {"name": "Subject", "value": format!("subject {id}")}
            ]}
        })
    }

    fn first_sync_fake() -> Fake {
        let mut f = Fake {
            history_id: "100",
            recent: vec!["a1".into(), "b2".into(), "c3".into(), "gone".into()],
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
        f.messages
            .insert("c3".into(), Ok(mail("c3", "t3", &["INBOX"], "100")));
        f
    }

    #[tokio::test]
    async fn a_first_sync_reads_the_unread_inbox_and_groups_threads_by_category() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        let fake = first_sync_fake();
        let summary = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| fake.clone())
            .await
            .unwrap();
        assert_eq!(summary.unread_threads, 1);
        assert!(!summary.incremental);
        assert_eq!(summary.accounts.len(), 1);
        assert!(summary.accounts[0].ok);

        let inbox = inbox_logic(&pool).await.unwrap();
        assert_eq!(inbox.threads.len(), 1);
        let t = &inbox.threads[0];
        assert_eq!(t.account_id, "a1");
        assert_eq!(t.account_email.as_deref(), Some("me@corp.example"));
        assert_eq!(
            (t.thread_id.as_str(), t.category.as_str(), t.message_count),
            ("t1", "updates", 2)
        );
        assert_eq!(t.subject, "subject b2");
        assert!(t.important);
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("100")
        );
        assert!(inbox.last_synced_at.is_some());
    }

    #[tokio::test]
    async fn two_accounts_stay_separate_and_one_failure_does_not_stop_the_other() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "acct1", "work@corp.example").await;
        seed_gmail_account(&pool, "acct2", "home@gmail.example").await;

        let make = |subj: &str| {
            let mut f = Fake {
                history_id: "100",
                recent: vec!["m1".into()],
                ..Default::default()
            };
            f.messages.insert(
                "m1".into(),
                Ok(json!({
                    "id": "m1", "threadId": "t1", "labelIds": ["INBOX", "UNREAD"], "snippet": "s",
                    "internalDate": at("500"),
                    "payload": {"headers": [
                        {"name": "From", "value": "Ada <ada@x.example>"},
                        {"name": "Subject", "value": subj}
                    ]}
                })),
            );
            f
        };
        let f1 = make("Work mail");
        let f2 = make("Home mail");
        let summary = sync_all_logic(&pool, &AtomicU64::new(0), now(), |aid| {
            if aid == "acct1" {
                f1.clone()
            } else {
                f2.clone()
            }
        })
        .await
        .unwrap();
        assert_eq!(summary.unread_threads, 2);
        let inbox = inbox_logic(&pool).await.unwrap();
        assert_eq!(inbox.threads.len(), 2);

        // Now acct1 fails auth while acct2 succeeds with a new message.
        let mut fail1 = Fake::default();
        fail1.history = Some(Err(GoogleError::Auth));
        let mut ok2 = Fake::default();
        ok2.history = Some(Ok((
            vec![json!({"messagesAdded": [{"message": {"id": "m2"}}]})],
            Some("200".into()),
        )));
        ok2.messages.insert(
            "m2".into(),
            Ok(mail("m2", "t2", &["INBOX", "UNREAD"], "900")),
        );

        let summary = sync_all_logic(&pool, &AtomicU64::new(0), now(), |aid| {
            if aid == "acct1" {
                fail1.clone()
            } else {
                ok2.clone()
            }
        })
        .await
        .unwrap();

        assert_eq!(summary.accounts.len(), 2);
        assert!(!summary.accounts[0].ok);
        assert_eq!(summary.accounts[0].error, Some(SyncErrorKind::Auth));
        assert!(summary.accounts[1].ok);

        // acct1's prior mail stayed cached AND acct2's new mail was added.
        let inbox = inbox_logic(&pool).await.unwrap();
        assert_eq!(inbox.threads.len(), 3);
        assert!(inbox
            .threads
            .iter()
            .any(|t| t.account_id == "acct1" && t.subject == "Work mail"));
        assert!(inbox
            .threads
            .iter()
            .any(|t| t.account_id == "acct2" && t.thread_id == "t2"));
    }

    #[tokio::test]
    async fn open_link_uses_authuser_and_validates_account_and_thread() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "acct1", "work+tag@corp.example").await;
        let url = open_link_logic(&pool, "acct1", "18c0ffee").await.unwrap();
        assert_eq!(
            url,
            "https://mail.google.com/mail/?authuser=work%2Btag%40corp.example#inbox/18c0ffee"
        );
        assert!(!url.contains("/u/0"));
        assert!(matches!(
            open_link_logic(&pool, "unknown", "18c0ffee").await,
            Err(CmdError::InvalidInput)
        ));
        assert!(matches!(
            open_link_logic(&pool, "bad/id", "18c0ffee").await,
            Err(CmdError::InvalidInput)
        ));
        assert!(matches!(
            open_link_logic(&pool, "acct1", "../bad").await,
            Err(CmdError::InvalidInput)
        ));
    }

    #[tokio::test]
    async fn the_next_sync_applies_history_changes_and_advances_the_history_id() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        sync_account_logic(&pool, "a1", &AtomicU64::new(0), &first_sync_fake(), now())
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
        let out = sync_account_logic(&pool, "a1", &AtomicU64::new(0), &fake, now())
            .await
            .unwrap();
        assert!(out.incremental);
        assert_eq!(out.remaining, 0);
        assert!(!out.rate_limited);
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
            gdb::load_sync_value(&pool, "a1", mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("120")
        );
    }

    #[tokio::test]
    async fn an_expired_history_id_falls_back_to_a_full_read() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        sync_account_logic(&pool, "a1", &AtomicU64::new(0), &first_sync_fake(), now())
            .await
            .unwrap();
        let mut fake = first_sync_fake();
        fake.history_id = "900";
        let out = sync_account_logic(&pool, "a1", &AtomicU64::new(0), &fake, now())
            .await
            .unwrap();
        assert!(!out.incremental);
        assert_eq!(out.remaining, 0);
        assert_eq!(
            fake.calls.lock().unwrap().as_slice(),
            ["history:100", "profile"]
        );
    }

    /// A message with a chosen age, sender, recipient and text.
    fn letter(id: &str, labels: &[&str], days_old: i64, from: &str, text: &str) -> Value {
        json!({
            "id": id, "threadId": "t1", "labelIds": labels, "snippet": "s",
            "internalDate": epoch_ms(now() - Duration::days(days_old)).to_string(),
            "payload": {
                "mimeType": "text/plain",
                "headers": [
                    {"name": "From", "value": from},
                    {"name": "To", "value": "me@corp.example"},
                    {"name": "Subject", "value": "Plan"}
                ],
                "body": {"data": base64::Engine::encode(
                    &base64::engine::general_purpose::URL_SAFE, text)}
            }
        })
    }

    /// An account with one unanswered thread holding `text`.
    fn one_letter(text: &str) -> Fake {
        let mut f = Fake {
            history_id: "1",
            recent: vec!["m1".into()],
            ..Default::default()
        };
        f.messages.insert(
            "m1".into(),
            Ok(letter("m1", &["INBOX"], 2, "bob@x.example", text)),
        );
        f
    }

    #[tokio::test]
    async fn turning_gmail_off_between_accounts_stops_the_sync() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "one@corp.example").await;
        seed_gmail_account(&pool, "a2", "two@corp.example").await;
        let generation = AtomicU64::new(0);
        // `a1` fails, then the module is turned off before `a2` starts.
        struct TurnsOff<'a>(&'a AtomicU64, Fake);
        impl MailApi for TurnsOff<'_> {
            async fn profile(&self) -> Result<Value, GoogleError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(GoogleError::NotFound)
            }
            async fn recent_ids(&self) -> Result<Vec<String>, GoogleError> {
                self.1.recent_ids().await
            }
            async fn history(
                &self,
                start: &str,
            ) -> Result<(Vec<Value>, Option<String>), GoogleError> {
                self.1.history(start).await
            }
            async fn message(&self, id: &str) -> Result<Value, GoogleError> {
                self.1.message(id).await
            }
        }
        let res = sync_all_logic(&pool, &generation, now(), |_| {
            TurnsOff(&generation, one_letter("late text"))
        })
        .await;
        assert!(matches!(res, Err(CmdError::WorkspaceChanged)));
        assert!(mdb::list_cached(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn text_is_cached_readable_and_kept_per_account() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        seed_gmail_account(&pool, "a2", "me@corp.example").await;
        sync_all_logic(&pool, &AtomicU64::new(0), now(), |aid| {
            one_letter(if aid == "a1" {
                "work text"
            } else {
                "home text"
            })
        })
        .await
        .unwrap();

        // Read mail is cached but is not in the Inbox list.
        assert!(inbox_logic(&pool).await.unwrap().threads.is_empty());
        for (account, text) in [("a1", "work text"), ("a2", "home text")] {
            let thread = thread_logic(&pool, account, "t1").await.unwrap();
            assert_eq!(thread.len(), 1);
            assert_eq!(thread[0].body_text.as_deref(), Some(text));
            assert_eq!(thread[0].to_addrs, ["me@corp.example"]);
        }
        assert_eq!(unanswered_logic(&pool, now()).await.unwrap().len(), 2);

        // Removing one account's data leaves the other's text.
        mdb::wipe_gmail_cache_for_account(&pool, "a1")
            .await
            .unwrap();
        assert!(thread_logic(&pool, "a1", "t1").await.unwrap().is_empty());
        assert_eq!(thread_logic(&pool, "a2", "t1").await.unwrap().len(), 1);
        let left = unanswered_logic(&pool, now()).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].account_id, "a2");

        assert!(matches!(
            thread_logic(&pool, "a2", "../x").await,
            Err(CmdError::InvalidInput)
        ));
        assert!(matches!(
            thread_logic(&pool, "A/2", "t1").await,
            Err(CmdError::InvalidInput)
        ));
    }

    #[tokio::test]
    async fn mail_outside_the_window_or_the_inbox_and_sent_is_pruned() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        let mut fake = Fake {
            history_id: "1",
            recent: ["in", "old", "out", "bin"].map(String::from).to_vec(),
            ..Default::default()
        };
        for (id, labels, days, from) in [
            ("in", &["INBOX"][..], 2, "bob@x.example"),
            ("old", &["INBOX"][..], 31, "bob@x.example"),
            ("out", &["SENT"][..], 1, "me@corp.example"),
            ("bin", &["SENT", "TRASH"][..], 1, "me@corp.example"),
        ] {
            fake.messages
                .insert(id.into(), Ok(letter(id, labels, days, from, id)));
        }
        sync_account_logic(&pool, "a1", &AtomicU64::new(0), &fake, now())
            .await
            .unwrap();
        let cached = |pool: SqlitePool| async move {
            thread_logic(&pool, "a1", "t1")
                .await
                .unwrap()
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(cached(pool.clone()).await, ["in", "out"]);

        // Archived mail leaves; 29 days later the sent one has aged out too.
        let mut archive = Fake {
            history: Some(Ok((
                vec![json!({"labelsRemoved": [{"message": {"id": "in"}}]})],
                Some("2".into()),
            ))),
            ..Default::default()
        };
        archive
            .messages
            .insert("in".into(), Ok(letter("in", &[], 2, "bob@x.example", "x")));
        sync_account_logic(&pool, "a1", &AtomicU64::new(0), &archive, now())
            .await
            .unwrap();
        assert_eq!(cached(pool.clone()).await, ["out"]);
        let quiet = Fake {
            history: Some(Ok((Vec::new(), Some("3".into())))),
            ..Default::default()
        };
        sync_account_logic(
            &pool,
            "a1",
            &AtomicU64::new(0),
            &quiet,
            now() + Duration::days(30),
        )
        .await
        .unwrap();
        assert!(cached(pool.clone()).await.is_empty());
    }

    #[tokio::test]
    async fn a_failed_read_keeps_the_cache_and_persists_what_was_read() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        sync_account_logic(&pool, "a1", &AtomicU64::new(0), &one_letter("kept"), now())
            .await
            .unwrap();
        let mut fake = one_letter("new");
        fake.recent = vec!["m1".into(), "m2".into()];
        fake.messages.insert("m2".into(), Err(GoogleError::Network));
        assert!(
            sync_account_logic(&pool, "a1", &AtomicU64::new(0), &fake, now())
                .await
                .is_err()
        );
        // m1 was read before the failure, m2 remains queued for the next sync.
        let thread = thread_logic(&pool, "a1", "t1").await.unwrap();
        assert_eq!(thread.len(), 1);
        assert_eq!(thread[0].body_text.as_deref(), Some("new"));
        assert_eq!(
            mdb::load_catch_up(&pool, "a1").await.unwrap().unwrap().ids,
            vec!["m2".to_string()]
        );

        // A failure on the very first message leaves cached content intact.
        let mut fail_first = one_letter("other");
        fail_first.recent = vec!["m2".into()];
        fail_first
            .messages
            .insert("m2".into(), Err(GoogleError::Network));
        assert!(
            sync_account_logic(&pool, "a1", &AtomicU64::new(0), &fail_first, now())
                .await
                .is_err()
        );
        let thread = thread_logic(&pool, "a1", "t1").await.unwrap();
        assert_eq!(thread[0].body_text.as_deref(), Some("new"));
    }

    #[tokio::test]
    async fn a_200_message_mailbox_finishes_in_three_calls_then_goes_incremental() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        let ids: Vec<String> = (0..200).map(|i| format!("m{i:03}")).collect();
        let mut fake = Fake {
            history_id: "500",
            recent: ids.clone(),
            ..Default::default()
        };
        for id in &ids {
            fake.messages
                .insert(id.clone(), Ok(mail(id, id, &["INBOX", "UNREAD"], "100")));
        }

        let r1 = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| fake.clone())
            .await
            .unwrap();
        assert_eq!(r1.catching_up.len(), 1);
        assert_eq!(r1.catching_up[0].remaining, 120);
        assert!(!r1.rate_limited);
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", mdb::HISTORY_ID_KEY)
                .await
                .unwrap(),
            None
        );

        let r2 = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| fake.clone())
            .await
            .unwrap();
        assert_eq!(r2.catching_up.len(), 1);
        assert_eq!(r2.catching_up[0].remaining, 40);

        let r3 = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| fake.clone())
            .await
            .unwrap();
        assert!(r3.catching_up.is_empty());
        assert_eq!(r3.unread_threads, 200);
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("500")
        );
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", mdb::CATCH_UP_KEY)
                .await
                .unwrap(),
            None
        );

        // Next sync is incremental starting from the FIRST history id ("500").
        let mut inc = Fake::default();
        inc.history = Some(Ok((vec![], Some("510".into()))));
        let r4 = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| inc.clone())
            .await
            .unwrap();
        assert!(r4.incremental);
        assert_eq!(inc.calls.lock().unwrap().as_slice(), ["history:500"]);
    }

    #[tokio::test]
    async fn rate_limit_after_ten_messages_keeps_those_ten_and_zero_read_sets_rate_limited() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        let ids: Vec<String> = (0..25).map(|i| format!("m{i:02}")).collect();
        let mut fake = Fake {
            history_id: "100",
            recent: ids.clone(),
            ..Default::default()
        };
        for (i, id) in ids.iter().enumerate() {
            if i < 10 {
                fake.messages
                    .insert(id.clone(), Ok(mail(id, id, &["INBOX", "UNREAD"], "100")));
            } else {
                fake.messages
                    .insert(id.clone(), Err(GoogleError::RateLimited(None)));
            }
        }

        let r1 = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| fake.clone())
            .await
            .unwrap();
        assert!(r1.accounts[0].ok);
        assert!(!r1.rate_limited);
        assert_eq!(r1.catching_up[0].remaining, 15);
        assert_eq!(inbox_logic(&pool).await.unwrap().threads.len(), 10);
        assert_eq!(
            mdb::load_catch_up(&pool, "a1")
                .await
                .unwrap()
                .unwrap()
                .ids
                .len(),
            15
        );

        // Next call hits rate limit on the very first message: normal result with rateLimited: true.
        let mut limited = Fake::default();
        for id in &ids[10..] {
            limited
                .messages
                .insert(id.clone(), Err(GoogleError::RateLimited(None)));
        }
        let r2 = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| limited.clone())
            .await
            .unwrap();
        assert!(r2.accounts[0].ok);
        assert!(r2.rate_limited);
        assert_eq!(r2.catching_up[0].remaining, 15);
        assert_eq!(inbox_logic(&pool).await.unwrap().threads.len(), 10);
    }

    #[tokio::test]
    async fn a_mail_deleted_during_catch_up_is_removed_and_does_not_block_completion() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        // Pre-seed cached messages m1 and m2.
        let mut initial = Fake {
            history_id: "10",
            recent: vec!["m1".into(), "m2".into()],
            ..Default::default()
        };
        initial.messages.insert(
            "m1".into(),
            Ok(mail("m1", "t1", &["INBOX", "UNREAD"], "100")),
        );
        initial.messages.insert(
            "m2".into(),
            Ok(mail("m2", "t2", &["INBOX", "UNREAD"], "200")),
        );
        sync_account_logic(&pool, "a1", &AtomicU64::new(0), &initial, now())
            .await
            .unwrap();

        // Catch-up lists m1 and m2, and m2 vanished (NotFound) before it could be read.
        mdb::save_catch_up(
            &pool,
            "a1",
            &mdb::CatchUp {
                history_id: Some("20".into()),
                ids: vec!["m1".into(), "m2".into()],
            },
        )
        .await
        .unwrap();
        let mut resume = Fake::default();
        resume.messages.insert(
            "m1".into(),
            Ok(mail("m1", "t1", &["INBOX", "UNREAD"], "100")),
        );
        // m2 is absent from `resume.messages` -> Fake returns NotFound.
        let out = sync_account_logic(&pool, "a1", &AtomicU64::new(0), &resume, now())
            .await
            .unwrap();
        assert_eq!(out.remaining, 0);
        let threads = inbox_logic(&pool).await.unwrap().threads;
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].thread_id, "t1");
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("20")
        );
    }

    #[tokio::test]
    async fn more_than_80_history_changes_become_a_catch_up_and_keep_untouched_mail() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        let mut initial = Fake {
            history_id: "100",
            recent: vec!["stay".into()],
            ..Default::default()
        };
        initial.messages.insert(
            "stay".into(),
            Ok(mail("stay", "stay", &["INBOX", "UNREAD"], "100")),
        );
        sync_account_logic(&pool, "a1", &AtomicU64::new(0), &initial, now())
            .await
            .unwrap();

        let records: Vec<Value> = (0..100)
            .map(|i| json!({"messagesAdded": [{"message": {"id": format!("c{i:03}")}}]}))
            .collect();
        let mut fake = Fake {
            history: Some(Ok((records, Some("200".into())))),
            ..Default::default()
        };
        for i in 0..100 {
            let id = format!("c{i:03}");
            fake.messages
                .insert(id.clone(), Ok(mail(&id, &id, &["INBOX", "UNREAD"], "200")));
        }

        let r1 = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| fake.clone())
            .await
            .unwrap();
        assert_eq!(r1.catching_up.len(), 1);
        assert_eq!(r1.catching_up[0].remaining, 20);
        // Untouched cached mail ("stay") is NOT deleted, and the first 80 changes were read.
        assert_eq!(r1.unread_threads, 81);
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("100")
        );

        let r2 = sync_all_logic(&pool, &AtomicU64::new(0), now(), |_| fake.clone())
            .await
            .unwrap();
        assert!(r2.catching_up.is_empty());
        assert_eq!(r2.unread_threads, 101);
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", mdb::HISTORY_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("200")
        );
    }

    #[tokio::test]
    async fn malformed_saved_catch_up_is_treated_as_none() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        gdb::save_sync_value(&pool, "a1", mdb::CATCH_UP_KEY, "{not valid")
            .await
            .unwrap();
        let out = sync_account_logic(&pool, "a1", &AtomicU64::new(0), &first_sync_fake(), now())
            .await
            .unwrap();
        assert_eq!(out.remaining, 0);
        assert_eq!(inbox_logic(&pool).await.unwrap().threads.len(), 1);
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", mdb::CATCH_UP_KEY)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn a_generation_change_discards_the_sync() {
        let (_d, pool) = pool().await;
        seed_gmail_account(&pool, "a1", "me@corp.example").await;
        let generation = Arc::new(AtomicU64::new(0));
        let mut fake = first_sync_fake();
        fake.bump = Some(generation.clone());
        let res = sync_account_logic(&pool, "a1", &generation, &fake, now()).await;
        assert!(matches!(res, Err(CmdError::WorkspaceChanged)));
        assert!(inbox_logic(&pool).await.unwrap().threads.is_empty());
    }
}
