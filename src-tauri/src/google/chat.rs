//! Google Chat: wire parsing (spaces, messages), the unread and mention rules,
//! plain-text message bodies and URL building. No I/O here.
//!
//! The Chat REST API (`chat.googleapis.com/v1`) is read with the user's own
//! credentials: `spaces` lists every space the user is in (spaces, group chats
//! and DMs), `users/me/spaces/{space}/spaceReadState` holds the read marker, and
//! `spaces/{space}/messages` takes a `createTime > "..."` filter.

use regex::Regex;
use serde_json::Value;
use time::{Duration, OffsetDateTime};

use super::calendar::{format_instant, parse_instant};

pub const API: &str = "https://chat.googleapis.com/v1";

/// Nothing older than this is "unread", even in a space that was never read.
pub const LOOKBACK_DAYS: i64 = 14;
/// Spaces whose read state is checked per sync (most recently active first).
pub const MAX_SPACES: usize = 60;
/// Unread messages read per space, and in total across spaces.
pub const MAX_MESSAGES_PER_SPACE: usize = 50;
pub const MAX_MESSAGES_TOTAL: usize = 400;
/// Threads inspected for "I took part" per sync. Each costs two requests, so the
/// Threads section can miss threads beyond this many.
pub const MAX_THREAD_CHECKS: usize = 15;
/// Pages of the space list (200 per page).
pub const MAX_SPACE_PAGES: usize = 5;
const SNIPPET_CHARS: usize = 140;
const MAX_TEXT_CHARS: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceKind {
    Channel,
    GroupDm,
    Dm,
}

impl SpaceKind {
    /// The neutral chat-board kind (`ChatConversation.kind`).
    pub fn as_str(self) -> &'static str {
        match self {
            SpaceKind::Channel => "channel",
            SpaceKind::GroupDm => "group_dm",
            SpaceKind::Dm => "dm",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSpace {
    /// The id after `spaces/`.
    pub id: String,
    pub kind: SpaceKind,
    pub name: Option<String>,
    pub last_active: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedMessage {
    /// The last segment of `spaces/{space}/messages/{id}`.
    pub id: String,
    pub thread_id: Option<String>,
    pub thread_reply: bool,
    /// `users/{id}` of the sender.
    pub sender_id: Option<String>,
    pub sender_name: Option<String>,
    pub text: String,
    pub created_at: String,
    pub created: OffsetDateTime,
    /// `users/{id}` of everyone @mentioned.
    pub mentioned: Vec<String>,
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|s| s.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// The id after `prefix` in a resource name like `spaces/AAA`.
fn segment(name: &str, prefix: &str) -> Option<String> {
    name.strip_prefix(prefix)
        .filter(|s| !s.is_empty() && !s.contains('/'))
        .map(str::to_string)
}

/// Ids that are safe to put in a path or link.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Parse one `spaces` item; `None` for a bot-only DM or an item without an id.
pub fn parse_space(v: &Value) -> Option<ParsedSpace> {
    let id = segment(v.get("name")?.as_str()?, "spaces/").filter(|i| valid_id(i))?;
    if v.get("singleUserBotDm").and_then(|b| b.as_bool()) == Some(true) {
        return None;
    }
    let kind = match (
        v.get("spaceType").and_then(|t| t.as_str()),
        v.get("type").and_then(|t| t.as_str()),
    ) {
        (Some("DIRECT_MESSAGE"), _) | (None, Some("DM")) => SpaceKind::Dm,
        (Some("GROUP_CHAT"), _) => SpaceKind::GroupDm,
        _ => SpaceKind::Channel,
    };
    Some(ParsedSpace {
        id,
        kind,
        name: str_field(v, "displayName"),
        last_active: str_field(v, "lastActiveTime").and_then(|t| parse_instant(&t)),
    })
}

pub fn parse_spaces(items: &[Value]) -> Vec<ParsedSpace> {
    items.iter().filter_map(parse_space).collect()
}

/// Parse one `messages` item; `None` for a deleted message or one without a
/// readable id or time.
pub fn parse_message(v: &Value) -> Option<ParsedMessage> {
    if v.get("deleteTime").is_some() {
        return None;
    }
    let name = v.get("name")?.as_str()?;
    let id = name.rsplit('/').next().filter(|i| valid_id(i))?.to_string();
    let created_at = str_field(v, "createTime")?;
    let created = parse_instant(&created_at)?;
    let thread_id = v
        .pointer("/thread/name")
        .and_then(|n| n.as_str())
        .and_then(|n| n.rsplit('/').next())
        .filter(|t| valid_id(t))
        .map(str::to_string);
    let raw = str_field(v, "text")
        .or_else(|| str_field(v, "formattedText"))
        .unwrap_or_default();
    let mentioned = v
        .get("annotations")
        .and_then(|a| a.as_array())
        .map(|anns| {
            anns.iter()
                .filter(|a| a.get("type").and_then(|t| t.as_str()) == Some("USER_MENTION"))
                // `ADD` is "added to the space", not an @mention.
                .filter(|a| a.pointer("/userMention/type").and_then(|t| t.as_str()) != Some("ADD"))
                .filter_map(|a| a.pointer("/userMention/user/name").and_then(|n| n.as_str()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some(ParsedMessage {
        id,
        thread_id,
        thread_reply: v.get("threadReply").and_then(|b| b.as_bool()) == Some(true),
        sender_id: v
            .pointer("/sender/name")
            .and_then(|n| n.as_str())
            .map(str::to_string),
        sender_name: v
            .pointer("/sender/displayName")
            .and_then(|n| n.as_str())
            .map(str::to_string)
            .filter(|n| !n.is_empty()),
        text: plain_text(&raw),
        created_at,
        created,
        mentioned,
    })
}

pub fn parse_messages(items: &[Value]) -> Vec<ParsedMessage> {
    items.iter().filter_map(parse_message).collect()
}

/// A message body as plain text: `<users/123|@Ada>` becomes `@Ada`,
/// `<https://x|label>` becomes `label`, an unnamed mention becomes `@someone`.
pub fn plain_text(raw: &str) -> String {
    use std::sync::OnceLock;
    static MARKUP: OnceLock<Regex> = OnceLock::new();
    let markup = MARKUP.get_or_init(|| Regex::new(r"<([^<>|\s]+)(?:\|([^<>]*))?>").unwrap());
    let text = markup.replace_all(raw, |c: &regex::Captures| {
        let target = &c[1];
        let label = c.get(2).map(|m| m.as_str()).filter(|l| !l.is_empty());
        if target == "users/all" {
            "@all".to_string()
        } else if target.starts_with("users/") {
            label.unwrap_or("@someone").to_string()
        } else if target.starts_with("http://") || target.starts_with("https://") {
            label.unwrap_or(target).to_string()
        } else {
            c[0].to_string()
        }
    });
    text.trim().chars().take(MAX_TEXT_CHARS).collect()
}

/// One line for a row: the first line, whitespace collapsed, cut to 140 chars.
pub fn snippet(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= SNIPPET_CHARS {
        line
    } else {
        let cut: String = line.chars().take(SNIPPET_CHARS - 1).collect();
        format!("{}…", cut.trim_end())
    }
}

/// Where unread starts: the read marker, but never earlier than the lookback.
pub fn unread_since(last_read: Option<OffsetDateTime>, now: OffsetDateTime) -> OffsetDateTime {
    let floor = now - Duration::days(LOOKBACK_DAYS);
    last_read.map_or(floor, |t| t.max(floor))
}

/// A message is unread when it is strictly after the read marker (full
/// sub-second precision) and was not sent by the viewer.
pub fn is_unread(m: &ParsedMessage, since: OffsetDateTime, me: Option<&str>) -> bool {
    m.created > since && !is_mine(m, me)
}

pub fn is_mine(m: &ParsedMessage, me: Option<&str>) -> bool {
    matches!((m.sender_id.as_deref(), me), (Some(s), Some(me)) if s == me)
}

/// True when the message @mentions the viewer (`users/{id}`).
pub fn mentions_me(m: &ParsedMessage, me: Option<&str>) -> bool {
    me.is_some_and(|me| m.mentioned.iter().any(|u| u == me))
}

/// A DM or group chat has no display name; name it after who wrote to you.
pub fn conversation_name(space: &ParsedSpace, unread: &[&ParsedMessage]) -> String {
    if let Some(n) = &space.name {
        return n.clone();
    }
    let mut names: Vec<&str> = Vec::new();
    for m in unread {
        if let Some(n) = m.sender_name.as_deref() {
            if !names.contains(&n) {
                names.push(n);
            }
        }
    }
    match (space.kind, names.as_slice()) {
        (SpaceKind::Dm, [first, ..]) => (*first).to_string(),
        (SpaceKind::Dm, []) => "Direct message".to_string(),
        (_, []) => "Group chat".to_string(),
        (_, [a, b, c, rest @ ..]) => {
            if rest.is_empty() {
                format!("{a}, {b}, {c}")
            } else {
                format!("{a}, {b}, {c} +{}", rest.len())
            }
        }
        (_, names) => names.join(", "),
    }
}

pub fn spaces_url(page_token: Option<&str>) -> String {
    let mut url = reqwest::Url::parse(&format!("{API}/spaces")).expect("valid");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("pageSize", "200");
        if let Some(t) = page_token {
            q.append_pair("pageToken", t);
        }
    }
    url.into()
}

pub fn read_state_url(space_id: &str) -> String {
    format!("{API}/users/me/spaces/{space_id}/spaceReadState")
}

pub fn thread_read_state_url(space_id: &str, thread_id: &str) -> String {
    format!("{API}/users/me/spaces/{space_id}/threads/{thread_id}/threadReadState")
}

/// My own membership, whose `member.name` is my `users/{id}`. Google takes the
/// account's email as an alias; there is no `members/me`.
pub fn my_membership_url(space_id: &str, email: &str) -> String {
    let mut url = reqwest::Url::parse(&format!("{API}/spaces/{space_id}/members")).expect("valid");
    url.path_segments_mut().expect("has a path").push(email);
    url.into()
}

/// Messages of a space, newest first. `filter` is a Chat list filter.
pub fn messages_url(
    space_id: &str,
    filter: &str,
    page_size: usize,
    page_token: Option<&str>,
) -> String {
    let mut url = reqwest::Url::parse(&format!("{API}/spaces/{space_id}/messages")).expect("valid");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("pageSize", &page_size.to_string());
        q.append_pair("orderBy", "createTime desc");
        if !filter.is_empty() {
            q.append_pair("filter", filter);
        }
        if let Some(t) = page_token {
            q.append_pair("pageToken", t);
        }
    }
    url.into()
}

/// `createTime > "<t>"`, the unread filter.
pub fn after_filter(since: OffsetDateTime) -> String {
    format!("createTime > \"{}\"", format_instant(since))
}

/// Every message of one thread (the thread name is unquoted in a filter).
pub fn thread_filter(space_id: &str, thread_id: &str) -> String {
    format!("thread.name = spaces/{space_id}/threads/{thread_id}")
}

/// `lastReadTime` of a read-state resource.
pub fn last_read(v: &Value) -> Option<OffsetDateTime> {
    str_field(v, "lastReadTime").and_then(|t| parse_instant(&t))
}

/// My `users/{id}` from `spaces/{space}/members/me`.
pub fn my_user_id(v: &Value) -> Option<String> {
    v.pointer("/member/name")
        .and_then(|n| n.as_str())
        .filter(|n| n.starts_with("users/") && n != &"users/app")
        .map(str::to_string)
}

/// "Open in Google Chat": a space is `room/<id>`, a DM `dm/<id>`, with `authuser`.
pub fn open_url(space_id: &str, kind: &str, email: Option<&str>) -> Option<String> {
    if !valid_id(space_id) {
        return None;
    }
    let seg = if kind == "dm" { "dm" } else { "room" };
    let base = format!("https://chat.google.com/{seg}/{space_id}");
    Some(super::with_authuser(&base, email))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t(s: &str) -> OffsetDateTime {
        parse_instant(s).unwrap()
    }

    #[test]
    fn parses_spaces_dms_and_group_chats() {
        let spaces = parse_spaces(&[
            json!({"name":"spaces/AAA","spaceType":"SPACE","displayName":"Eng","lastActiveTime":"2026-12-10T10:00:00Z"}),
            json!({"name":"spaces/BBB","spaceType":"DIRECT_MESSAGE"}),
            json!({"name":"spaces/CCC","spaceType":"GROUP_CHAT"}),
            json!({"name":"spaces/DDD","type":"DM"}),
            json!({"name":"spaces/EEE","spaceType":"DIRECT_MESSAGE","singleUserBotDm":true}),
            json!({"name":"nonsense"}),
        ]);
        let kinds: Vec<_> = spaces.iter().map(|s| (s.id.as_str(), s.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("AAA", SpaceKind::Channel),
                ("BBB", SpaceKind::Dm),
                ("CCC", SpaceKind::GroupDm),
                ("DDD", SpaceKind::Dm)
            ]
        );
        assert_eq!(spaces[0].name.as_deref(), Some("Eng"));
        assert_eq!(spaces[0].last_active, Some(t("2026-12-10T10:00:00Z")));
        assert_eq!(spaces[1].name, None);
    }

    fn msg(name: &str, at: &str, sender: &str, text: &str) -> Value {
        json!({"name":name,"createTime":at,"sender":{"name":sender,"displayName":"Ada"},"text":text})
    }

    #[test]
    fn parses_a_message_with_thread_and_mentions() {
        let m = parse_message(&json!({
            "name":"spaces/AAA/messages/m1.m1","createTime":"2026-12-10T10:00:00.250Z",
            "sender":{"name":"users/7","displayName":"Ada","type":"HUMAN"},
            "text":"@Me please look",
            "thread":{"name":"spaces/AAA/threads/T1"},"threadReply":true,
            "annotations":[
                {"type":"USER_MENTION","userMention":{"user":{"name":"users/1"},"type":"MENTION"}},
                {"type":"USER_MENTION","userMention":{"user":{"name":"users/2"},"type":"ADD"}},
                {"type":"RICH_LINK"}
            ]
        }))
        .unwrap();
        assert_eq!(m.id, "m1.m1");
        assert_eq!(m.thread_id.as_deref(), Some("T1"));
        assert!(m.thread_reply);
        assert_eq!(m.sender_name.as_deref(), Some("Ada"));
        assert_eq!(m.mentioned, vec!["users/1"]);
        assert!(mentions_me(&m, Some("users/1")));
        assert!(!mentions_me(&m, Some("users/2")));
        assert!(!mentions_me(&m, None));
    }

    #[test]
    fn deleted_or_unreadable_messages_are_dropped() {
        assert!(parse_message(&json!({"name":"spaces/A/messages/x","createTime":"2026-12-10T10:00:00Z","deleteTime":"2026-12-10T11:00:00Z"})).is_none());
        assert!(
            parse_message(&json!({"name":"spaces/A/messages/x","createTime":"yesterday"}))
                .is_none()
        );
        assert!(parse_message(&json!({"createTime":"2026-12-10T10:00:00Z"})).is_none());
    }

    #[test]
    fn unread_follows_the_read_marker_to_the_subsecond_and_skips_my_own() {
        let since = t("2026-12-10T10:00:00.500Z");
        let before = parse_message(&msg(
            "spaces/A/messages/1",
            "2026-12-10T10:00:00.100Z",
            "users/7",
            "x",
        ))
        .unwrap();
        let after = parse_message(&msg(
            "spaces/A/messages/2",
            "2026-12-10T10:00:00.900Z",
            "users/7",
            "x",
        ))
        .unwrap();
        let mine = parse_message(&msg(
            "spaces/A/messages/3",
            "2026-12-10T10:05:00Z",
            "users/1",
            "x",
        ))
        .unwrap();
        assert!(!is_unread(&before, since, Some("users/1")));
        assert!(is_unread(&after, since, Some("users/1")));
        assert!(!is_unread(&mine, since, Some("users/1")));
        // Without a known identity nothing is filtered as mine.
        assert!(is_unread(&mine, since, None));
    }

    #[test]
    fn the_lookback_caps_how_far_back_unread_reaches() {
        let now = t("2026-12-20T00:00:00Z");
        assert_eq!(unread_since(None, now), t("2026-12-06T00:00:00Z"));
        assert_eq!(
            unread_since(Some(t("2026-01-01T00:00:00Z")), now),
            t("2026-12-06T00:00:00Z")
        );
        assert_eq!(
            unread_since(Some(t("2026-12-19T00:00:00Z")), now),
            t("2026-12-19T00:00:00Z")
        );
    }

    #[test]
    fn plain_text_resolves_markup() {
        assert_eq!(
            plain_text("hi <users/123|@Ada> and <users/456>"),
            "hi @Ada and @someone"
        );
        assert_eq!(plain_text("<users/all> standup"), "@all standup");
        assert_eq!(
            plain_text("see <https://x.example/a|the doc>"),
            "see the doc"
        );
        assert_eq!(
            plain_text("see <https://x.example/a>"),
            "see https://x.example/a"
        );
        assert_eq!(plain_text("1 < 2 and 3 > 2"), "1 < 2 and 3 > 2");
        assert_eq!(snippet("a\n  b   c"), "a b c");
        assert!(snippet(&"x".repeat(500)).chars().count() <= SNIPPET_CHARS);
    }

    #[test]
    fn dms_and_group_chats_are_named_after_who_wrote() {
        let parse = |n: &str, ty: &str, who: &str| {
            (
                parse_space(&json!({"name":format!("spaces/{n}"),"spaceType":ty})).unwrap(),
                parse_message(&json!({"name":"spaces/A/messages/1","createTime":"2026-12-10T10:00:00Z","sender":{"name":who,"displayName":who}})).unwrap(),
            )
        };
        let (dm, m) = parse("A", "DIRECT_MESSAGE", "Grace");
        assert_eq!(conversation_name(&dm, &[&m]), "Grace");
        assert_eq!(conversation_name(&dm, &[]), "Direct message");
        let (group, a) = parse("B", "GROUP_CHAT", "Ada");
        let (_, b) = parse("B", "GROUP_CHAT", "Bob");
        assert_eq!(conversation_name(&group, &[&a, &b, &a]), "Ada, Bob");
        assert_eq!(conversation_name(&group, &[]), "Group chat");
        let named =
            parse_space(&json!({"name":"spaces/N","spaceType":"SPACE","displayName":"Eng"}))
                .unwrap();
        assert_eq!(conversation_name(&named, &[&a]), "Eng");
    }

    #[test]
    fn urls_filter_by_time_and_thread() {
        let u = messages_url(
            "AAA",
            &after_filter(t("2026-12-10T10:00:00Z")),
            50,
            Some("p"),
        );
        assert!(u.starts_with("https://chat.googleapis.com/v1/spaces/AAA/messages?"));
        assert!(u.contains("filter=createTime+%3E+%222026-12-10T10%3A00%3A00Z%22"));
        assert!(u.contains("orderBy=createTime+desc") && u.contains("pageToken=p"));
        assert_eq!(
            thread_filter("AAA", "T1"),
            "thread.name = spaces/AAA/threads/T1"
        );
        assert_eq!(
            read_state_url("AAA"),
            "https://chat.googleapis.com/v1/users/me/spaces/AAA/spaceReadState"
        );
        assert!(thread_read_state_url("AAA", "T1").ends_with("/threads/T1/threadReadState"));
    }

    #[test]
    fn my_identity_comes_from_my_membership_not_an_app() {
        assert_eq!(
            my_user_id(&json!({"member":{"name":"users/42","type":"HUMAN"}})).as_deref(),
            Some("users/42")
        );
        assert_eq!(my_user_id(&json!({"member":{"name":"users/app"}})), None);
        assert_eq!(my_user_id(&json!({})), None);
    }

    #[test]
    fn open_links_stay_on_google_chat() {
        assert_eq!(
            open_url("AAA", "channel", Some("me@corp.example")).as_deref(),
            Some("https://chat.google.com/room/AAA?authuser=me%40corp.example")
        );
        assert_eq!(
            open_url("AAA", "group_dm", None).as_deref(),
            Some("https://chat.google.com/room/AAA")
        );
        assert_eq!(
            open_url("AAA", "dm", Some("a@b.c")).as_deref(),
            Some("https://chat.google.com/dm/AAA?authuser=a%40b.c")
        );
        assert_eq!(open_url("../x", "dm", None), None);
    }
}
