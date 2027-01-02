//! Google Chat catch-up (read-only): unread messages per space, @mentions of
//! the viewer and threads the viewer took part in, served to the provider-neutral
//! chat board. Wrappers stay thin; `sync_logic` takes the API as a trait so it
//! is testable without a network.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use futures_util::stream::{self, StreamExt, TryStreamExt};
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use tauri::State;
use time::OffsetDateTime;

use super::google::map_google_err;
use super::{AppState, CmdError};
use crate::db::google as gdb;
use crate::db::google_chat as cdb;
use crate::db::slack::ThreadRow;
use crate::db::teams::{ChatConversationRow, ChatMessageRow};
use crate::google::calendar::format_instant;
use crate::google::chat::{self, ParsedMessage, ParsedSpace};
use crate::google::client::paginate;
use crate::google::{GoogleAccountHandle, GoogleError};
use crate::modules::ModuleId;

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ChatCatchup {
    pub conversations: Vec<ChatConversationRow>,
    pub mentions: Vec<ChatMessageRow>,
    pub threads: Vec<ThreadRow>,
    pub last_synced_at: Option<String>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatSyncSummary {
    pub synced: bool,
    pub conversation_count: i64,
    pub unread_total: i64,
}

/// The Chat reads one sync makes. A trait so tests can script the answers.
#[allow(async_fn_in_trait)]
pub trait ChatApi {
    async fn spaces(&self) -> Result<Vec<Value>, GoogleError>;
    async fn read_state(&self, space: &str) -> Result<Value, GoogleError>;
    async fn thread_read_state(&self, space: &str, thread: &str) -> Result<Value, GoogleError>;
    async fn messages(
        &self,
        space: &str,
        filter: &str,
        max: usize,
    ) -> Result<Vec<Value>, GoogleError>;
    async fn my_membership(&self, space: &str) -> Result<Value, GoogleError>;
}

impl ChatApi for GoogleAccountHandle {
    async fn spaces(&self) -> Result<Vec<Value>, GoogleError> {
        let paged = paginate("spaces", chat::MAX_SPACE_PAGES, |t| async move {
            self.get_json(&chat::spaces_url(t.as_deref())).await
        })
        .await?;
        Ok(paged.items)
    }

    async fn read_state(&self, space: &str) -> Result<Value, GoogleError> {
        self.get_json(&chat::read_state_url(space)).await
    }

    async fn thread_read_state(&self, space: &str, thread: &str) -> Result<Value, GoogleError> {
        self.get_json(&chat::thread_read_state_url(space, thread))
            .await
    }

    async fn messages(
        &self,
        space: &str,
        filter: &str,
        max: usize,
    ) -> Result<Vec<Value>, GoogleError> {
        let page = self
            .get_json(&chat::messages_url(space, filter, max, None))
            .await?;
        Ok(page
            .get("messages")
            .and_then(|m| m.as_array())
            .cloned()
            .unwrap_or_default())
    }

    async fn my_membership(&self, space: &str) -> Result<Value, GoogleError> {
        let email = gdb::accounts_for_service(&self.pool, ModuleId::GoogleChat)
            .await
            .ok()
            .and_then(|all| all.into_iter().find(|a| a.id == self.account_id))
            .and_then(|a| a.email)
            .ok_or(GoogleError::Forbidden)?;
        self.get_json(&chat::my_membership_url(space, &email)).await
    }
}

/// A space the account can't read (or an odd payload) is skipped so the rest
/// still sync. Network, auth, rate-limit and 5xx errors hit every space alike,
/// so they fail the sync and keep the prior cache.
fn skippable(e: &GoogleError) -> bool {
    matches!(
        e,
        GoogleError::Forbidden
            | GoogleError::NotFound
            | GoogleError::Gone
            | GoogleError::Malformed
            | GoogleError::Api(_)
    )
}

struct SpaceUnread {
    space: ParsedSpace,
    since: OffsetDateTime,
    /// Unread messages from others, newest first (thread replies included).
    unread: Vec<ParsedMessage>,
}

/// Spaces read at the same time: quicker, while staying well inside Chat's rate limit.
const PARALLEL_SPACES: usize = 6;

/// The unread replies of one thread I wrote in; `None` when there are none, I
/// never took part, or it can't be read.
async fn thread_unread<A: ChatApi>(
    api: &A,
    found: &SpaceUnread,
    thread_id: String,
    me: &str,
    now: OffsetDateTime,
) -> Result<Option<(cdb::ThreadInsert, Vec<cdb::MessageInsert>)>, CmdError> {
    let space_id = &found.space.id;
    let items = match api
        .messages(space_id, &chat::thread_filter(space_id, &thread_id), 100)
        .await
    {
        Ok(i) => i,
        Err(e) if skippable(&e) => return Ok(None),
        Err(e) => return Err(map_google_err(e)),
    };
    let all = chat::parse_messages(&items);
    if !all.iter().any(|m| chat::is_mine(m, Some(me))) {
        return Ok(None);
    }
    let since = match api.thread_read_state(space_id, &thread_id).await {
        Ok(v) => chat::last_read(&v)
            .map(|t| chat::unread_since(Some(t), now))
            .unwrap_or(found.since),
        Err(e) if skippable(&e) => found.since,
        Err(e) => return Err(map_google_err(e)),
    };
    let mut replies: Vec<&ParsedMessage> = all
        .iter()
        .filter(|m| chat::is_unread(m, since, Some(me)))
        .collect();
    replies.sort_by_key(|m| std::cmp::Reverse(m.created));
    let Some(latest) = replies.first() else {
        return Ok(None);
    };
    let row = cdb::ThreadInsert {
        space_id: space_id.clone(),
        thread_id,
        unread_replies: replies.len() as i64,
        has_mention: replies.iter().any(|m| chat::mentions_me(m, Some(me))),
        latest_at: latest.created_at.clone(),
        latest_message_id: latest.id.clone(),
    };
    let messages = replies
        .iter()
        .map(|m| message_row(space_id, m, Some(me)))
        .collect();
    Ok(Some((row, messages)))
}

/// One space's unread messages; `None` when there are none or it can't be read.
async fn space_unread<A: ChatApi>(
    api: &A,
    space: ParsedSpace,
    me: Option<&str>,
    now: OffsetDateTime,
) -> Result<Option<SpaceUnread>, CmdError> {
    let marker = match api.read_state(&space.id).await {
        Ok(v) => chat::last_read(&v),
        // Never read: everything inside the lookback is unread.
        Err(GoogleError::NotFound) => None,
        Err(e) if skippable(&e) => return Ok(None),
        Err(e) => return Err(map_google_err(e)),
    };
    let since = chat::unread_since(marker, now);
    // Nothing was said after the marker: no message request needed.
    if space.last_active.is_some_and(|t| t <= since) {
        return Ok(None);
    }
    let items = match api
        .messages(
            &space.id,
            &chat::after_filter(since),
            chat::MAX_MESSAGES_PER_SPACE,
        )
        .await
    {
        Ok(i) => i,
        Err(e) if skippable(&e) => return Ok(None),
        Err(e) => return Err(map_google_err(e)),
    };
    let mut unread: Vec<ParsedMessage> = chat::parse_messages(&items)
        .into_iter()
        .filter(|m| chat::is_unread(m, since, me))
        .collect();
    if unread.is_empty() {
        return Ok(None);
    }
    unread.sort_by_key(|m| std::cmp::Reverse(m.created));
    Ok(Some(SpaceUnread {
        space,
        since,
        unread,
    }))
}

pub const LIVE_SPACES: usize = 25;
/// A search for a person looks further back than the plain list.
pub const SEARCH_SPACES: usize = 100;
const LIVE_PEEK: usize = 15;

pub struct LiveConversation {
    pub id: String,
    pub kind: &'static str,
    pub name: String,
    pub time: Option<String>,
    pub snippet: Option<String>,
}

fn who(m: &ParsedMessage, me: Option<&str>) -> String {
    if chat::is_mine(m, me) {
        "Me (the owner)".to_string()
    } else {
        m.sender_name
            .clone()
            .unwrap_or_else(|| "Someone".to_string())
    }
}

/// The newest conversations as Chat has them now, direct messages included,
/// read or not. The sync cache only holds unread ones. Nothing is stored.
/// My `users/{id}`, asked of the first few spaces until one answers.
async fn find_me<A: ChatApi>(api: &A, spaces: &[&str]) -> Result<Option<String>, CmdError> {
    for space in spaces.iter().take(3) {
        match api.my_membership(space).await {
            Ok(v) => {
                if let Some(id) = chat::my_user_id(&v) {
                    return Ok(Some(id));
                }
            }
            Err(e) if skippable(&e) => {}
            Err(e) => return Err(map_google_err(e)),
        }
    }
    Ok(None)
}

pub async fn live_conversations<A: ChatApi>(
    api: &A,
    me: Option<&str>,
    person: Option<&str>,
) -> Result<Vec<LiveConversation>, CmdError> {
    let mut spaces = chat::parse_spaces(&api.spaces().await.map_err(map_google_err)?);
    spaces.sort_by_key(|s| std::cmp::Reverse(s.last_active));
    let person = person.map(str::to_lowercase);
    spaces.truncate(if person.is_some() {
        SEARCH_SPACES
    } else {
        LIVE_SPACES
    });
    // Not saved yet when no sync has run since signing in.
    let found = match me {
        Some(_) => None,
        None => {
            let ids: Vec<&str> = spaces.iter().map(|s| s.id.as_str()).collect();
            find_me(api, &ids).await?
        }
    };
    let me = me.or(found.as_deref());
    let person = person.as_deref();
    let found: Vec<Option<LiveConversation>> =
        stream::iter(spaces.into_iter().map(|space| async move {
            let mut messages = match api.messages(&space.id, "", LIVE_PEEK).await {
                Ok(items) => chat::parse_messages(&items),
                Err(e) if skippable(&e) => Vec::new(),
                Err(e) => return Err(map_google_err(e)),
            };
            messages.sort_by_key(|m| std::cmp::Reverse(m.created));
            let others: Vec<&ParsedMessage> =
                messages.iter().filter(|m| !chat::is_mine(m, me)).collect();
            let name = chat::conversation_name(&space, &others);
            if let Some(wanted) = person {
                let has = |text: &str| text.to_lowercase().contains(wanted);
                if !has(&name)
                    && !others
                        .iter()
                        .any(|m| m.sender_name.as_deref().is_some_and(has))
                {
                    return Ok(None);
                }
            }
            Ok(Some(LiveConversation {
                name,
                kind: space.kind.as_str(),
                time: space.last_active.map(format_instant),
                snippet: messages
                    .first()
                    .map(|m| format!("{}: {}", who(m, me), m.text)),
                id: space.id,
            }))
        }))
        .buffered(PARALLEL_SPACES)
        .try_collect()
        .await?;
    Ok(found.into_iter().flatten().collect())
}

/// `(who, text, time, mentions me)` for the newest messages, oldest first.
pub async fn live_messages<A: ChatApi>(
    api: &A,
    space_id: &str,
    me: Option<&str>,
    max: usize,
) -> Result<Vec<(Option<String>, Option<String>, String, bool)>, CmdError> {
    if !chat::valid_id(space_id) {
        return Err(CmdError::Internal);
    }
    let found = match me {
        Some(_) => None,
        None => find_me(api, &[space_id]).await?,
    };
    let me = me.or(found.as_deref());
    let items = api
        .messages(space_id, "", max)
        .await
        .map_err(map_google_err)?;
    let mut messages = chat::parse_messages(&items);
    messages.sort_by_key(|m| m.created);
    Ok(messages
        .iter()
        .map(|m| {
            (
                Some(who(m, me)),
                Some(m.text.clone()),
                m.created_at.clone(),
                chat::mentions_me(m, me),
            )
        })
        .collect())
}

const SEARCH_DAYS_PAGE: usize = 100;
const SEARCH_HITS: usize = 30;

pub struct ChatHit {
    pub space_id: String,
    pub thread_id: Option<String>,
    pub conversation: String,
    pub who: String,
    pub time: String,
    pub text: String,
}

/// Messages containing `query` since `since`, in the most recently active
/// conversations. Chat has no search for users, so each one is read.
pub async fn live_search<A: ChatApi>(
    api: &A,
    me: Option<&str>,
    query: &str,
    since: OffsetDateTime,
) -> Result<Vec<ChatHit>, CmdError> {
    let mut spaces = chat::parse_spaces(&api.spaces().await.map_err(map_google_err)?);
    spaces.retain(|s| s.last_active.is_some_and(|t| t >= since));
    spaces.sort_by_key(|s| std::cmp::Reverse(s.last_active));
    spaces.truncate(LIVE_SPACES);
    let wanted = query.to_lowercase();
    let filter = chat::after_filter(since);
    let mut hits = Vec::new();
    for space in &spaces {
        let messages = match api.messages(&space.id, &filter, SEARCH_DAYS_PAGE).await {
            Ok(items) => chat::parse_messages(&items),
            Err(e) if skippable(&e) => continue,
            Err(e) => return Err(map_google_err(e)),
        };
        let others: Vec<&ParsedMessage> =
            messages.iter().filter(|m| !chat::is_mine(m, me)).collect();
        let name = chat::conversation_name(space, &others);
        for m in messages
            .iter()
            .filter(|m| m.text.to_lowercase().contains(&wanted))
        {
            hits.push(ChatHit {
                space_id: space.id.clone(),
                thread_id: m.thread_id.clone(),
                conversation: name.clone(),
                who: who(m, me),
                time: m.created_at.clone(),
                text: m.text.clone(),
            });
        }
    }
    hits.sort_by(|a, b| b.time.cmp(&a.time));
    hits.truncate(SEARCH_HITS);
    Ok(hits)
}

/// The connected account and the viewer's own Chat id, if a sync has found it.
pub async fn live_account(
    state: &AppState,
) -> Result<(std::sync::Arc<GoogleAccountHandle>, Option<String>), CmdError> {
    let acct = gdb::accounts_for_service(&state.pool, ModuleId::GoogleChat)
        .await
        .map_err(|_| CmdError::Internal)?
        .into_iter()
        .next()
        .ok_or(CmdError::GoogleNotConfigured)?;
    let me = gdb::load_sync_value(&state.pool, &acct.id, cdb::USER_ID_KEY)
        .await
        .map_err(|_| CmdError::Internal)?;
    Ok((state.google.account(&acct.id), me))
}

fn message_row(space_id: &str, m: &ParsedMessage, me: Option<&str>) -> cdb::MessageInsert {
    cdb::MessageInsert {
        space_id: space_id.to_string(),
        id: m.id.clone(),
        thread_id: m.thread_id.clone(),
        user_id: m.sender_id.clone(),
        user_name: Some(
            m.sender_name
                .clone()
                .unwrap_or_else(|| "Someone".to_string()),
        ),
        text: m.text.clone(),
        is_mention: chat::mentions_me(m, me),
        created_at: m.created_at.clone(),
    }
}

/// Read the account's spaces and rebuild the catch-up cache. A failure leaves
/// the prior cache untouched; a generation change (sign-out, account move,
/// module disabled mid-flight) discards the result.
pub async fn sync_logic<A: ChatApi>(
    pool: &SqlitePool,
    account_id: &str,
    generation: &AtomicU64,
    api: &A,
    now: OffsetDateTime,
) -> Result<ChatSyncSummary, CmdError> {
    let gen0 = generation.load(Ordering::SeqCst);
    let db_err = |_| CmdError::Internal;

    let listed = api.spaces().await.map_err(map_google_err)?;
    let floor = chat::unread_since(None, now);
    let mut spaces = chat::parse_spaces(&listed);
    spaces.retain(|s| s.last_active.is_none_or(|t| t > floor));
    spaces.sort_by_key(|s| std::cmp::Reverse(s.last_active));
    spaces.truncate(chat::MAX_SPACES);

    // The viewer's own Chat id: stored once per account, looked up from my membership.
    let mut me = gdb::load_sync_value(pool, account_id, cdb::USER_ID_KEY)
        .await
        .map_err(db_err)?;
    if me.is_none() {
        let ids: Vec<&str> = spaces.iter().map(|s| s.id.as_str()).collect();
        me = find_me(api, &ids).await?;
    }

    // Each space needs its read marker, then maybe its messages, so several
    // spaces are read at once. `buffered` keeps the most-recent-first order.
    let looked: Vec<Option<SpaceUnread>> = stream::iter(spaces.into_iter().map(|space| {
        let me = me.as_deref();
        async move { space_unread(api, space, me, now).await }
    }))
    .buffered(PARALLEL_SPACES)
    .try_collect()
    .await?;

    let mut found: Vec<SpaceUnread> = Vec::new();
    let mut total = 0usize;
    for space in looked.into_iter().flatten() {
        if total >= chat::MAX_MESSAGES_TOTAL {
            break;
        }
        total += space.unread.len();
        found.push(space);
    }

    // Threads I took part in with replies after their read marker. Each
    // candidate costs two requests, so only the newest few are inspected.
    let mut candidates: BTreeMap<(usize, String), OffsetDateTime> = BTreeMap::new();
    for (i, f) in found.iter().enumerate() {
        for m in f.unread.iter().filter(|m| m.thread_reply) {
            if let Some(t) = &m.thread_id {
                let at = candidates.entry((i, t.clone())).or_insert(m.created);
                *at = (*at).max(m.created);
            }
        }
    }
    let mut candidates: Vec<_> = candidates.into_iter().collect();
    candidates.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    candidates.truncate(chat::MAX_THREAD_CHECKS);

    let mut thread_rows: Vec<cdb::ThreadInsert> = Vec::new();
    let mut thread_msgs: Vec<cdb::MessageInsert> = Vec::new();
    if let Some(me_id) = me.as_deref() {
        let read: Vec<Option<(cdb::ThreadInsert, Vec<cdb::MessageInsert>)>> =
            stream::iter(candidates.into_iter().map(|((i, thread_id), _)| {
                let space = &found[i];
                async move { thread_unread(api, space, thread_id, me_id, now).await }
            }))
            .buffered(PARALLEL_SPACES)
            .try_collect()
            .await?;
        for (row, messages) in read.into_iter().flatten() {
            thread_rows.push(row);
            thread_msgs.extend(messages);
        }
    }

    let mut space_rows: Vec<cdb::SpaceInsert> = Vec::new();
    let mut msg_rows: Vec<cdb::MessageInsert> = Vec::new();
    let mut unread_total = 0i64;
    for f in &found {
        // Thread replies belong to the Threads section, not the space's count.
        let in_space = f.unread.iter().filter(|m| !m.thread_reply).count() as i64;
        let has_mention = f.unread.iter().any(|m| chat::mentions_me(m, me.as_deref()));
        let has_thread = thread_rows.iter().any(|t| t.space_id == f.space.id);
        if in_space == 0 && !has_mention && !has_thread {
            continue;
        }
        let latest = &f.unread[0];
        let senders: Vec<&ParsedMessage> = f.unread.iter().collect();
        unread_total += in_space;
        space_rows.push(cdb::SpaceInsert {
            id: f.space.id.clone(),
            kind: f.space.kind.as_str().to_string(),
            name: Some(chat::conversation_name(&f.space, &senders)),
            unread_count: in_space,
            has_mention,
            latest_at: Some(latest.created_at.clone()),
            latest_message_id: Some(latest.id.clone()),
            latest_snippet: Some(chat::snippet(&latest.text)),
        });
        msg_rows.extend(
            f.unread
                .iter()
                .map(|m| message_row(&f.space.id, m, me.as_deref())),
        );
    }
    msg_rows.extend(thread_msgs);

    if generation.load(Ordering::SeqCst) != gen0 {
        return Err(CmdError::WorkspaceChanged);
    }
    cdb::replace_catchup(
        pool,
        account_id,
        &space_rows,
        &thread_rows,
        &msg_rows,
        me.as_deref(),
        &format_instant(now),
    )
    .await
    .map_err(db_err)?;
    Ok(ChatSyncSummary {
        synced: true,
        conversation_count: space_rows.len() as i64,
        unread_total,
    })
}

pub async fn catchup_logic(pool: &SqlitePool) -> Result<ChatCatchup, CmdError> {
    let e = |_| CmdError::Internal;
    Ok(ChatCatchup {
        conversations: cdb::list_conversations(pool).await.map_err(e)?,
        mentions: cdb::list_mentions(pool).await.map_err(e)?,
        threads: cdb::list_threads(pool).await.map_err(e)?,
        last_synced_at: gdb::latest_sync_value(pool, cdb::SYNCED_AT_KEY)
            .await
            .map_err(e)?,
    })
}

// ---- Tauri commands -------------------------------------------------------

#[tauri::command]
pub async fn sync_google_chat(state: State<'_, AppState>) -> Result<ChatSyncSummary, CmdError> {
    state.require(crate::modules::ModuleId::GoogleChat)?;
    let _g = state.google.chat_lock.lock().await;
    // It may have been turned off while this waited for the lock.
    state.require(crate::modules::ModuleId::GoogleChat)?;
    let acct = gdb::accounts_for_service(&state.pool, ModuleId::GoogleChat)
        .await
        .map_err(|_| CmdError::Internal)?
        .into_iter()
        .next()
        .ok_or(CmdError::GoogleNotConfigured)?;
    let handle = state.google.account(&acct.id);
    sync_logic(
        &state.pool,
        &acct.id,
        &state.google.chat_generation,
        handle.as_ref(),
        OffsetDateTime::now_utc(),
    )
    .await
}

#[tauri::command]
pub async fn get_google_chat_catchup(state: State<'_, AppState>) -> Result<ChatCatchup, CmdError> {
    state.require(crate::modules::ModuleId::GoogleChat)?;
    catchup_logic(&state.pool).await
}

#[tauri::command]
pub async fn get_google_chat_messages(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Vec<ChatMessageRow>, CmdError> {
    state.require(crate::modules::ModuleId::GoogleChat)?;
    cdb::list_space_messages(&state.pool, &conversation_id)
        .await
        .map_err(|_| CmdError::Internal)
}

/// The https Google Chat link for a space (`room/<id>`, or `dm/<id>`), with `authuser`.
#[tauri::command]
pub async fn google_chat_open_link(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<String, CmdError> {
    state.require(crate::modules::ModuleId::GoogleChat)?;
    let kind = cdb::space_kind(&state.pool, &conversation_id)
        .await
        .map_err(|_| CmdError::Internal)?;
    let email = gdb::accounts_for_service(&state.pool, ModuleId::GoogleChat)
        .await
        .map_err(|_| CmdError::Internal)?
        .into_iter()
        .next()
        .and_then(|a| a.email);
    chat::open_url(
        &conversation_id,
        kind.as_deref().unwrap_or("channel"),
        email.as_deref(),
    )
    .ok_or(CmdError::InvalidInput)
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
        spaces: Vec<Value>,
        me: Option<Value>,
        read: HashMap<String, Result<Value, GoogleError>>,
        thread_read: HashMap<String, Value>,
        /// Keyed by space id, or by the exact thread filter.
        messages: HashMap<String, Result<Vec<Value>, GoogleError>>,
        calls: Mutex<Vec<String>>,
        bump: Option<Arc<AtomicU64>>,
    }

    impl ChatApi for Fake {
        async fn spaces(&self) -> Result<Vec<Value>, GoogleError> {
            Ok(self.spaces.clone())
        }
        async fn read_state(&self, space: &str) -> Result<Value, GoogleError> {
            self.read.get(space).cloned().unwrap_or(Ok(json!({})))
        }
        async fn thread_read_state(&self, space: &str, thread: &str) -> Result<Value, GoogleError> {
            self.thread_read
                .get(&format!("{space}/{thread}"))
                .cloned()
                .ok_or(GoogleError::NotFound)
        }
        async fn messages(
            &self,
            space: &str,
            filter: &str,
            _max: usize,
        ) -> Result<Vec<Value>, GoogleError> {
            self.calls.lock().unwrap().push(format!("messages:{space}"));
            if let Some(g) = &self.bump {
                g.fetch_add(1, Ordering::SeqCst);
            }
            let key = if filter.starts_with("thread.name") {
                filter
            } else {
                space
            };
            self.messages.get(key).cloned().unwrap_or(Ok(Vec::new()))
        }
        async fn my_membership(&self, _space: &str) -> Result<Value, GoogleError> {
            self.me.clone().ok_or(GoogleError::Forbidden)
        }
    }

    fn msg(space: &str, id: &str, at: &str, from: &str, name: &str, text: &str) -> Value {
        json!({
            "name": format!("spaces/{space}/messages/{id}"), "createTime": at, "text": text,
            "sender": {"name": from, "displayName": name}
        })
    }

    #[tokio::test]
    async fn live_reading_keeps_read_and_own_messages_and_names_direct_messages() {
        let mut fake = scenario();
        fake.spaces = vec![json!({"name":"spaces/D","spaceType":"DIRECT_MESSAGE"})];
        fake.messages.insert(
            "D".to_string(),
            Ok(vec![
                msg("D", "2", "2026-12-11T08:31:00Z", "users/me", "Me", "reply"),
                msg("D", "1", "2026-12-11T08:30:00Z", "users/2", "Nur", "hello"),
            ]),
        );
        let list = live_conversations(&fake, Some("users/me"), None)
            .await
            .unwrap();
        assert_eq!((list[0].name.as_str(), list[0].kind), ("Nur", "dm"));
        assert_eq!(list[0].snippet.as_deref(), Some("Me (the owner): reply"));
        let rows = live_messages(&fake, "D", Some("users/me"), 40)
            .await
            .unwrap();
        assert_eq!(rows[0].1.as_deref(), Some("hello"));
        assert_eq!(rows[1].0.as_deref(), Some("Me (the owner)"));
        assert!(live_messages(&fake, "D/../x", None, 40).await.is_err());
    }

    #[tokio::test]
    async fn live_reading_finds_out_which_messages_are_mine() {
        let mut fake = scenario();
        fake.me = Some(json!({"member":{"name":"users/me"}}));
        fake.spaces = vec![json!({"name":"spaces/D","spaceType":"DIRECT_MESSAGE"})];
        fake.messages.insert(
            "D".to_string(),
            Ok(vec![
                msg("D", "2", "2026-12-11T08:31:00Z", "users/me", "Me", "reply"),
                msg("D", "1", "2026-12-11T08:30:00Z", "users/2", "Nur", "hello"),
            ]),
        );
        let list = live_conversations(&fake, None, Some("NUR")).await.unwrap();
        assert_eq!(list[0].name, "Nur");
        assert!(live_conversations(&fake, None, Some("latin"))
            .await
            .unwrap()
            .is_empty());
        assert_eq!(list[0].snippet.as_deref(), Some("Me (the owner): reply"));
        let rows = live_messages(&fake, "D", None, 40).await.unwrap();
        assert_eq!(rows[1].0.as_deref(), Some("Me (the owner)"));
        assert_eq!(
            chat::my_membership_url("D", "a/b@x.com"),
            "https://chat.googleapis.com/v1/spaces/D/members/a%2Fb@x.com"
        );
    }

    fn scenario() -> Fake {
        let mut dm = msg(
            "A",
            "m1",
            "2026-12-11T08:30:00Z",
            "users/2",
            "Grace",
            "ping @Me",
        );
        dm["annotations"] = json!([{"type":"USER_MENTION","userMention":{"user":{"name":"users/1"},"type":"MENTION"}}]);
        let mine = msg("A", "m2", "2026-12-11T08:40:00Z", "users/1", "Me", "on it");
        let top = msg(
            "B",
            "b1",
            "2026-12-11T07:30:00Z",
            "users/3",
            "Bob",
            "hello team",
        );
        let mut reply = msg(
            "B",
            "b2",
            "2026-12-11T07:45:00Z",
            "users/3",
            "Bob",
            "a reply",
        );
        reply["thread"] = json!({"name": "spaces/B/threads/T1"});
        reply["threadReply"] = json!(true);
        let mut root = msg(
            "B",
            "b0",
            "2026-12-10T10:00:00Z",
            "users/1",
            "Me",
            "my question",
        );
        root["thread"] = json!({"name": "spaces/B/threads/T1"});
        let mut fake = Fake {
            spaces: vec![
                json!({"name":"spaces/A","spaceType":"DIRECT_MESSAGE","lastActiveTime":"2026-12-11T08:40:00Z"}),
                json!({"name":"spaces/B","spaceType":"SPACE","displayName":"Eng","lastActiveTime":"2026-12-11T07:45:00Z"}),
                json!({"name":"spaces/C","spaceType":"SPACE","displayName":"Quiet","lastActiveTime":"2026-12-11T06:00:00Z"}),
            ],
            me: Some(json!({"member":{"name":"users/1"}})),
            ..Default::default()
        };
        fake.read.insert(
            "A".into(),
            Ok(json!({"lastReadTime":"2026-12-11T08:00:00Z"})),
        );
        fake.read.insert(
            "B".into(),
            Ok(json!({"lastReadTime":"2026-12-11T07:00:00Z"})),
        );
        fake.read.insert(
            "C".into(),
            Ok(json!({"lastReadTime":"2026-12-11T07:00:00Z"})),
        );
        fake.messages.insert("A".into(), Ok(vec![mine, dm]));
        fake.messages
            .insert("B".into(), Ok(vec![reply.clone(), top]));
        fake.messages.insert(
            "thread.name = spaces/B/threads/T1".into(),
            Ok(vec![reply, root]),
        );
        fake.thread_read.insert(
            "B/T1".into(),
            json!({"lastReadTime":"2026-12-11T07:00:00Z"}),
        );
        fake
    }

    #[tokio::test]
    async fn sync_builds_unread_mentions_and_threads_and_skips_quiet_spaces() {
        let (_d, pool) = pool().await;
        gdb::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let fake = scenario();
        let gen = AtomicU64::new(0);
        let summary = sync_logic(&pool, "a1", &gen, &fake, now()).await.unwrap();
        assert_eq!(
            summary,
            ChatSyncSummary {
                synced: true,
                conversation_count: 2,
                unread_total: 2
            }
        );
        // Space C was last active before its read marker: no message request.
        assert!(!fake
            .calls
            .lock()
            .unwrap()
            .contains(&"messages:C".to_string()));

        let board = catchup_logic(&pool).await.unwrap();
        let a = board.conversations.iter().find(|c| c.id == "A").unwrap();
        assert_eq!(a.name.as_deref(), Some("Grace"));
        assert_eq!(
            (a.kind.as_str(), a.unread_count, a.has_mention),
            ("dm", 1, true)
        );
        let b = board.conversations.iter().find(|c| c.id == "B").unwrap();
        // The thread reply is not counted in the space; the top-level message is.
        assert_eq!((b.name.as_deref(), b.unread_count), (Some("Eng"), 1));
        assert_eq!(board.mentions.len(), 1);
        assert_eq!(board.mentions[0].user_name.as_deref(), Some("Grace"));
        assert_eq!(board.threads.len(), 1);
        assert_eq!(
            (
                board.threads[0].thread_ts.as_str(),
                board.threads[0].unread_replies,
                board.threads[0].conversation_name.as_deref()
            ),
            ("T1", 1, Some("Eng"))
        );
        assert!(board.last_synced_at.is_some());
        assert_eq!(
            gdb::load_sync_value(&pool, "a1", cdb::USER_ID_KEY)
                .await
                .unwrap()
                .as_deref(),
            Some("users/1")
        );
    }

    #[tokio::test]
    async fn a_thread_i_never_posted_in_is_not_listed() {
        let (_d, pool) = pool().await;
        gdb::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let mut fake = scenario();
        let mut reply = msg(
            "B",
            "b2",
            "2026-12-11T07:45:00Z",
            "users/3",
            "Bob",
            "a reply",
        );
        reply["thread"] = json!({"name": "spaces/B/threads/T1"});
        fake.messages
            .insert("thread.name = spaces/B/threads/T1".into(), Ok(vec![reply]));
        sync_logic(&pool, "a1", &AtomicU64::new(0), &fake, now())
            .await
            .unwrap();
        assert!(catchup_logic(&pool).await.unwrap().threads.is_empty());
    }

    #[tokio::test]
    async fn a_generation_change_discards_the_sync() {
        let (_d, pool) = pool().await;
        gdb::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let gen = Arc::new(AtomicU64::new(0));
        let mut fake = scenario();
        fake.bump = Some(gen.clone());
        let res = sync_logic(&pool, "a1", &gen, &fake, now()).await;
        assert!(matches!(res, Err(CmdError::WorkspaceChanged)));
        assert!(catchup_logic(&pool).await.unwrap().conversations.is_empty());
    }

    #[tokio::test]
    async fn an_unreadable_space_is_skipped_but_auth_failures_keep_the_cache() {
        let (_d, pool) = pool().await;
        gdb::upsert_account(&pool, "a1", Some("me@corp.example"), &[], "t")
            .await
            .unwrap();
        let gen = AtomicU64::new(0);
        let mut fake = scenario();
        fake.read.insert("A".into(), Err(GoogleError::Forbidden));
        let ok = sync_logic(&pool, "a1", &gen, &fake, now()).await.unwrap();
        assert_eq!(ok.conversation_count, 1);

        let mut fake = scenario();
        fake.messages.insert("A".into(), Err(GoogleError::Auth));
        let res = sync_logic(&pool, "a1", &gen, &fake, now()).await;
        assert!(matches!(res, Err(CmdError::GoogleAuth)));
        // The earlier cache (space B only) is untouched.
        let board = catchup_logic(&pool).await.unwrap();
        assert_eq!(board.conversations.len(), 1);
        assert_eq!(board.conversations[0].id, "B");
    }

    #[test]
    fn skippable_errors_exclude_auth_network_and_rate_limits() {
        assert!(skippable(&GoogleError::Forbidden));
        assert!(skippable(&GoogleError::Api(400)));
        assert!(!skippable(&GoogleError::Auth));
        assert!(!skippable(&GoogleError::Network));
        assert!(!skippable(&GoogleError::RateLimited(None)));
        assert!(!skippable(&GoogleError::Server));
    }
}
