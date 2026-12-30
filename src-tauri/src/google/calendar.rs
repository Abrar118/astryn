//! Google Calendar: wire parsing (calendar list, events), Asia/Dhaka day
//! bucketing, the rolling sync window and URL building. No I/O here.

use regex::Regex;
use serde_json::{json, Value};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, Duration, OffsetDateTime, UtcOffset};

use super::GoogleError;

pub const API: &str = "https://www.googleapis.com/calendar/v3";

/// Rolling sync window around today.
pub const WINDOW_PAST_DAYS: i64 = 30;
pub const WINDOW_FUTURE_DAYS: i64 = 90;
/// A calendar is fully re-read at least this often, so the window keeps rolling
/// (an incremental sync keeps the filter of the full sync that issued its token).
pub const FULL_RESYNC_DAYS: i64 = 7;

/// Asia/Dhaka is UTC+6 with no daylight saving (abolished in 2009), so a fixed
/// offset is exact for the dates this app handles.
fn dhaka() -> UtcOffset {
    UtcOffset::from_hms(6, 0, 0).expect("valid offset")
}

/// The Dhaka calendar date (YYYY-MM-DD) of an instant.
pub fn dhaka_day(t: OffsetDateTime) -> String {
    t.to_offset(dhaka()).date().to_string()
}

pub fn parse_instant(s: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(s, &Rfc3339).ok()
}

fn parse_date(s: &str) -> Option<Date> {
    Date::parse(s, &Iso8601::DATE).ok()
}

pub fn format_instant(t: OffsetDateTime) -> String {
    t.to_offset(UtcOffset::UTC)
        .format(&Rfc3339)
        .unwrap_or_default()
}

/// `timeMin` / `timeMax` for a full sync, and the earliest Dhaka day kept.
pub struct Window {
    pub time_min: String,
    pub time_max: String,
    pub first_day: String,
}

pub fn window(now: OffsetDateTime) -> Window {
    Window {
        time_min: format_instant(now - Duration::days(WINDOW_PAST_DAYS)),
        time_max: format_instant(now + Duration::days(WINDOW_FUTURE_DAYS)),
        first_day: dhaka_day(now - Duration::days(WINDOW_PAST_DAYS)),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedCalendar {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub primary: bool,
    pub access_role: Option<String>,
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// `#rrggbb` only, so the value is safe to use as a CSS color.
fn hex_color(v: &Value, key: &str) -> Option<String> {
    str_field(v, key).filter(|c| {
        c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|h| h.is_ascii_hexdigit())
    })
}

pub fn parse_calendar_list(items: &[Value]) -> Vec<ParsedCalendar> {
    items
        .iter()
        .filter(|c| !c.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false))
        .filter_map(|c| {
            let id = str_field(c, "id")?;
            let name = str_field(c, "summaryOverride")
                .or_else(|| str_field(c, "summary"))
                .unwrap_or_else(|| id.clone());
            Some(ParsedCalendar {
                id,
                name,
                color: hex_color(c, "backgroundColor"),
                primary: c.get("primary").and_then(|p| p.as_bool()).unwrap_or(false),
                access_role: str_field(c, "accessRole"),
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedEvent {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub html_link: Option<String>,
    pub meet_link: Option<String>,
    pub all_day: bool,
    /// Timed: UTC RFC 3339. All-day: the date.
    pub start_at: String,
    /// Timed: UTC RFC 3339. All-day: the (exclusive) end date.
    pub end_at: String,
    /// First and last Dhaka day the event touches (inclusive).
    pub start_day: String,
    pub end_day: String,
    pub attendee_count: i64,
}

/// Keep links only when they are https on a Google host.
fn google_link(v: Option<String>) -> Option<String> {
    v.filter(|l| {
        reqwest::Url::parse(l).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str()
                    .is_some_and(|h| h == "google.com" || h.ends_with(".google.com"))
        })
    })
}

fn meet_link(v: &Value) -> Option<String> {
    let from_entry_points = v
        .pointer("/conferenceData/entryPoints")
        .and_then(|e| e.as_array())
        .and_then(|eps| {
            eps.iter()
                .find(|e| e.get("entryPointType").and_then(|t| t.as_str()) == Some("video"))
        })
        .and_then(|e| str_field(e, "uri"));
    google_link(from_entry_points.or_else(|| str_field(v, "hangoutLink")))
}

const MAX_DESCRIPTION: usize = 4000;

/// Descriptions are often HTML; show them as plain text.
pub fn plain_text(html: &str) -> String {
    use std::sync::OnceLock;
    static BREAKS: OnceLock<Regex> = OnceLock::new();
    static TAGS: OnceLock<Regex> = OnceLock::new();
    let breaks =
        BREAKS.get_or_init(|| Regex::new(r"(?i)<br\s*/?>|</?(?:p|li|div)(?:\s[^>]*)?>").unwrap());
    let tags = TAGS.get_or_init(|| Regex::new(r"<[^>]*>").unwrap());
    let text = breaks.replace_all(html, "\n");
    let text = tags.replace_all(&text, "");
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    static BLANKS: OnceLock<Regex> = OnceLock::new();
    let blanks = BLANKS.get_or_init(|| Regex::new(r"\n{3,}").unwrap());
    let text = blanks.replace_all(text.trim(), "\n\n");
    text.chars().take(MAX_DESCRIPTION).collect()
}

/// One `events` item as a cache change.
#[derive(Debug, PartialEq)]
pub enum EventChange {
    Upsert(Box<ParsedEvent>),
    /// A cancelled item (Google may send only its id and status).
    Delete(String),
}

/// Classify one `events` item; `None` when it has no id or readable times.
pub fn event_change(v: &Value) -> Option<EventChange> {
    let id = str_field(v, "id")?;
    if v.get("status").and_then(|s| s.as_str()) == Some("cancelled") {
        return Some(EventChange::Delete(id));
    }
    parse_event(v).map(|e| EventChange::Upsert(Box::new(e)))
}

/// Parse one non-cancelled `events` item.
fn parse_event(v: &Value) -> Option<ParsedEvent> {
    let id = str_field(v, "id")?;
    let title = str_field(v, "summary").unwrap_or_else(|| "(No title)".to_string());
    let description = str_field(v, "description")
        .map(|d| plain_text(&d))
        .filter(|d| !d.is_empty());
    let common = |all_day, start_at, end_at, start_day, end_day| ParsedEvent {
        id: id.clone(),
        title: title.clone(),
        description: description.clone(),
        location: str_field(v, "location"),
        html_link: google_link(str_field(v, "htmlLink")),
        meet_link: meet_link(v),
        all_day,
        start_at,
        end_at,
        start_day,
        end_day,
        attendee_count: v
            .get("attendees")
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter(|p| !p.get("resource").and_then(|r| r.as_bool()).unwrap_or(false))
                    .count() as i64
            })
            .unwrap_or(0),
    };

    if let Some(start) = v.pointer("/start/date").and_then(|d| d.as_str()) {
        let first = parse_date(start)?;
        // `end.date` is exclusive; a missing/odd end means a single day.
        let end = v
            .pointer("/end/date")
            .and_then(|d| d.as_str())
            .and_then(parse_date)
            .filter(|e| *e > first)
            .unwrap_or(first + Duration::days(1));
        let last = end - Duration::days(1);
        return Some(common(
            true,
            first.to_string(),
            end.to_string(),
            first.to_string(),
            last.to_string(),
        ));
    }

    let start = parse_instant(v.pointer("/start/dateTime")?.as_str()?)?;
    let end = v
        .pointer("/end/dateTime")
        .and_then(|d| d.as_str())
        .and_then(parse_instant)
        .filter(|e| *e > start)
        .unwrap_or(start);
    // An event ending exactly at midnight does not touch the next day.
    let last = if end > start {
        end - Duration::seconds(1)
    } else {
        start
    };
    Some(common(
        false,
        format_instant(start),
        format_instant(end),
        dhaka_day(start),
        dhaka_day(last),
    ))
}

pub fn calendar_list_url(page_token: Option<&str>) -> String {
    let mut url = reqwest::Url::parse(&format!("{API}/users/me/calendarList")).expect("valid");
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("maxResults", "250");
        q.append_pair("minAccessRole", "freeBusyReader");
        if let Some(t) = page_token {
            q.append_pair("pageToken", t);
        }
    }
    url.to_string()
}

/// What an `events.list` call asks for.
pub enum EventQuery<'a> {
    /// Everything inside the window, recurring events expanded.
    Full {
        time_min: &'a str,
        time_max: &'a str,
    },
    /// Changes since a previous sync (its filters are baked into the token).
    Incremental { sync_token: &'a str },
}

pub fn events_url(calendar_id: &str, query: &EventQuery, page_token: Option<&str>) -> String {
    let mut url = reqwest::Url::parse(API).expect("valid");
    url.path_segments_mut()
        .expect("has path")
        .extend(["calendars", calendar_id, "events"]);
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("singleEvents", "true");
        q.append_pair("maxResults", "250");
        match query {
            EventQuery::Full { time_min, time_max } => {
                q.append_pair("timeMin", time_min);
                q.append_pair("timeMax", time_max);
            }
            EventQuery::Incremental { sync_token } => {
                q.append_pair("syncToken", sync_token);
            }
        }
        if let Some(t) = page_token {
            q.append_pair("pageToken", t);
        }
    }
    url.to_string()
}

/// URL for `events.insert`. `sendUpdates=all` only when attendees are present;
/// `conferenceDataVersion=1` only when creating a Google Meet link.
pub fn create_event_url(
    api_base: &str,
    calendar_id: &str,
    has_attendees: bool,
    meet: bool,
) -> String {
    let mut url = reqwest::Url::parse(api_base).expect("valid");
    url.path_segments_mut()
        .expect("has path")
        .extend(["calendars", calendar_id, "events"]);
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("sendUpdates", if has_attendees { "all" } else { "none" });
        if meet {
            q.append_pair("conferenceDataVersion", "1");
        }
    }
    url.to_string()
}

/// Fields for building an `events.insert` JSON body.
pub struct NewEvent<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub start: &'a str,
    pub end: &'a str,
    pub all_day: bool,
    pub location: Option<&'a str>,
    pub description: Option<&'a str>,
    pub attendees: &'a [String],
    pub meet: bool,
}

pub fn create_event_body(e: &NewEvent<'_>) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("id".into(), json!(e.id));
    map.insert("summary".into(), json!(e.title));
    if e.all_day {
        map.insert("start".into(), json!({ "date": e.start }));
        map.insert("end".into(), json!({ "date": e.end }));
    } else {
        map.insert("start".into(), json!({ "dateTime": e.start }));
        map.insert("end".into(), json!({ "dateTime": e.end }));
    }
    if let Some(loc) = e.location.filter(|s| !s.is_empty()) {
        map.insert("location".into(), json!(loc));
    }
    if let Some(desc) = e.description.filter(|s| !s.is_empty()) {
        map.insert("description".into(), json!(desc));
    }
    if !e.attendees.is_empty() {
        let list: Vec<Value> = e
            .attendees
            .iter()
            .map(|email| json!({ "email": email }))
            .collect();
        map.insert("attendees".into(), Value::Array(list));
    }
    if e.meet {
        map.insert(
            "conferenceData".into(),
            json!({
                "createRequest": {
                    "requestId": e.id,
                    "conferenceSolutionKey": { "type": "hangoutsMeet" }
                }
            }),
        );
    }
    Value::Object(map)
}

/// Map a Google error from an `events.list` call to "re-read the calendar in full".
pub fn needs_full_resync(e: &GoogleError) -> bool {
    matches!(e, GoogleError::Gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dhaka_bucketing_crosses_the_utc_date() {
        // 20:30 UTC on Dec 6 is 02:30 on Dec 7 in Dhaka.
        let t = parse_instant("2026-12-06T20:30:00Z").unwrap();
        assert_eq!(dhaka_day(t), "2026-12-07");
        let t = parse_instant("2026-12-06T17:59:59Z").unwrap();
        assert_eq!(dhaka_day(t), "2026-12-06");
    }

    #[test]
    fn parses_a_timed_event_with_a_foreign_offset() {
        let e = parse_event(&json!({
            "id":"a1","summary":"Standup","location":"Room 4",
            "htmlLink":"https://www.google.com/calendar/event?eid=x",
            "hangoutLink":"https://meet.google.com/abc-defg-hij",
            "start":{"dateTime":"2026-12-07T09:00:00-05:00"},
            "end":{"dateTime":"2026-12-07T09:30:00-05:00"},
            "attendees":[{"email":"a"},{"email":"b"},{"email":"room","resource":true}]
        }))
        .unwrap();
        assert!(!e.all_day);
        assert_eq!(e.start_at, "2026-12-07T14:00:00Z");
        // 14:00 UTC is 20:00 in Dhaka, the same day.
        assert_eq!(
            (e.start_day.as_str(), e.end_day.as_str()),
            ("2026-12-07", "2026-12-07")
        );
        assert_eq!(e.attendee_count, 2);
        assert_eq!(
            e.meet_link.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(e.location.as_deref(), Some("Room 4"));
    }

    #[test]
    fn an_all_day_event_uses_its_dates_and_an_exclusive_end() {
        let e = parse_event(&json!({
            "id":"b","summary":"Offsite",
            "start":{"date":"2026-12-10"},"end":{"date":"2026-12-12"}
        }))
        .unwrap();
        assert!(e.all_day);
        assert_eq!(
            (e.start_day.as_str(), e.end_day.as_str()),
            ("2026-12-10", "2026-12-11")
        );
        assert_eq!(
            (e.start_at.as_str(), e.end_at.as_str()),
            ("2026-12-10", "2026-12-12")
        );
        // A single all-day event ends the same day it starts.
        let one = parse_event(
            &json!({"id":"c","start":{"date":"2026-12-10"},"end":{"date":"2026-12-11"}}),
        )
        .unwrap();
        assert_eq!(one.end_day, "2026-12-10");
        assert_eq!(one.title, "(No title)");
    }

    #[test]
    fn an_event_ending_at_midnight_does_not_touch_the_next_day() {
        // 18:00Z = 00:00 Dhaka. Starts 22:00 Dhaka the day before.
        let e = parse_event(&json!({
            "id":"d","start":{"dateTime":"2026-12-06T16:00:00Z"},"end":{"dateTime":"2026-12-06T18:00:00Z"}
        }))
        .unwrap();
        assert_eq!(
            (e.start_day.as_str(), e.end_day.as_str()),
            ("2026-12-06", "2026-12-06")
        );
        let spans = parse_event(&json!({
            "id":"e","start":{"dateTime":"2026-12-06T16:00:00Z"},"end":{"dateTime":"2026-12-06T19:00:00Z"}
        }))
        .unwrap();
        assert_eq!(spans.end_day, "2026-12-07");
    }

    #[test]
    fn cancelled_items_and_recurring_instances_parse() {
        // A bare cancelled stub (no times) is still a deletion by id.
        assert_eq!(
            event_change(&json!({"id":"x_20261207","status":"cancelled"})),
            Some(EventChange::Delete("x_20261207".into()))
        );
        assert_eq!(
            event_change(&json!({
                "id":"r_20261207T040000Z","status":"cancelled","recurringEventId":"r",
                "start":{"dateTime":"2026-12-07T04:00:00Z"}
            })),
            Some(EventChange::Delete("r_20261207T040000Z".into()))
        );
        assert_eq!(event_change(&json!({"status":"confirmed"})), None);
        // singleEvents=true expands a series into instances with their own ids.
        let inst = parse_event(&json!({
            "id":"r_20261214T040000Z","recurringEventId":"r","summary":"Weekly",
            "start":{"dateTime":"2026-12-14T04:00:00Z"},"end":{"dateTime":"2026-12-14T05:00:00Z"}
        }))
        .unwrap();
        assert_eq!(inst.id, "r_20261214T040000Z");
    }

    #[test]
    fn foreign_links_are_dropped_and_html_becomes_text() {
        let e = parse_event(&json!({
            "id":"f","htmlLink":"https://evil.example/x","hangoutLink":"http://meet.google.com/x",
            "description":"Agenda<br>1. &amp; stuff<p>Bring <b>slides</b></p>",
            "start":{"date":"2026-12-10"}
        }))
        .unwrap();
        assert_eq!(e.html_link, None);
        assert_eq!(e.meet_link, None);
        assert_eq!(
            e.description.as_deref(),
            Some("Agenda\n1. & stuff\nBring slides")
        );
    }

    #[test]
    fn video_entry_point_wins_over_hangout_link() {
        let e = parse_event(&json!({
            "id":"g","start":{"date":"2026-12-10"},
            "hangoutLink":"https://meet.google.com/old",
            "conferenceData":{"entryPoints":[
              {"entryPointType":"phone","uri":"tel:+1"},
              {"entryPointType":"video","uri":"https://meet.google.com/new"}]}
        }))
        .unwrap();
        assert_eq!(e.meet_link.as_deref(), Some("https://meet.google.com/new"));
    }

    #[test]
    fn parses_the_calendar_list() {
        let list = parse_calendar_list(&[
            json!({"id":"me@corp.example","summary":"me@corp.example","primary":true,"backgroundColor":"#9fe1e7","accessRole":"owner"}),
            json!({"id":"team","summary":"Team","summaryOverride":"My team","backgroundColor":"red"}),
            json!({"id":"gone","deleted":true}),
        ]);
        assert_eq!(list.len(), 2);
        assert!(list[0].primary);
        assert_eq!(list[0].color.as_deref(), Some("#9fe1e7"));
        assert_eq!(list[1].name, "My team");
        assert_eq!(list[1].color, None);
    }

    #[test]
    fn urls_encode_the_calendar_id_and_choose_the_right_filters() {
        let full = events_url(
            "a b@group.calendar.google.com",
            &EventQuery::Full {
                time_min: "2026-11-06T00:00:00Z",
                time_max: "2027-03-06T00:00:00Z",
            },
            Some("pg"),
        );
        assert!(full.starts_with(
            "https://www.googleapis.com/calendar/v3/calendars/a%20b@group.calendar.google.com/events?"
        ));
        assert!(
            full.contains("singleEvents=true")
                && full.contains("timeMin=")
                && full.contains("pageToken=pg")
        );
        let inc = events_url(
            "primary",
            &EventQuery::Incremental { sync_token: "tok" },
            None,
        );
        assert!(inc.contains("syncToken=tok") && !inc.contains("timeMin"));
        assert!(needs_full_resync(&GoogleError::Gone));
        assert!(!needs_full_resync(&GoogleError::Server));
    }

    #[test]
    fn the_window_is_minus_30_to_plus_90_days() {
        let now = parse_instant("2026-12-06T00:00:00Z").unwrap();
        let w = window(now);
        assert_eq!(w.time_min, "2026-11-06T00:00:00Z");
        assert_eq!(w.time_max, "2027-03-06T00:00:00Z");
        assert_eq!(w.first_day, "2026-11-06");
    }

    #[test]
    fn create_event_url_sets_send_updates_and_conference_version_only_when_needed() {
        assert_eq!(
            create_event_url(API, "primary", false, false),
            "https://www.googleapis.com/calendar/v3/calendars/primary/events?sendUpdates=none"
        );
        assert_eq!(
            create_event_url(API, "team@group.calendar.google.com", true, false),
            "https://www.googleapis.com/calendar/v3/calendars/team@group.calendar.google.com/events?sendUpdates=all"
        );
        assert_eq!(
            create_event_url(API, "a b", false, true),
            "https://www.googleapis.com/calendar/v3/calendars/a%20b/events?sendUpdates=none&conferenceDataVersion=1"
        );
        assert_eq!(
            create_event_url(API, "primary", true, true),
            "https://www.googleapis.com/calendar/v3/calendars/primary/events?sendUpdates=all&conferenceDataVersion=1"
        );
    }

    #[test]
    fn create_event_body_matches_timed_all_day_attendees_and_meet() {
        let timed = create_event_body(&NewEvent {
            id: "a1d0123456789abcdef0123",
            title: "Review",
            start: "2026-12-31T04:00:00Z",
            end: "2026-12-31T05:00:00Z",
            all_day: false,
            location: Some("Room 4"),
            description: Some("Notes"),
            attendees: &["a@example.com".into(), "b@example.com".into()],
            meet: true,
        });
        assert_eq!(
            timed,
            json!({
                "id": "a1d0123456789abcdef0123",
                "summary": "Review",
                "start": { "dateTime": "2026-12-31T04:00:00Z" },
                "end": { "dateTime": "2026-12-31T05:00:00Z" },
                "location": "Room 4",
                "description": "Notes",
                "attendees": [{ "email": "a@example.com" }, { "email": "b@example.com" }],
                "conferenceData": {
                    "createRequest": {
                        "requestId": "a1d0123456789abcdef0123",
                        "conferenceSolutionKey": { "type": "hangoutsMeet" }
                    }
                }
            })
        );

        let all_day = create_event_body(&NewEvent {
            id: "a2d0123456789abcdef0123",
            title: "Offsite",
            start: "2026-12-31",
            end: "2027-01-02",
            all_day: true,
            location: None,
            description: None,
            attendees: &[],
            meet: false,
        });
        assert_eq!(
            all_day,
            json!({
                "id": "a2d0123456789abcdef0123",
                "summary": "Offsite",
                "start": { "date": "2026-12-31" },
                "end": { "date": "2027-01-02" }
            })
        );
    }
}
