//! Changing and deleting events, and finding free time. A change is drafted
//! from the event as it is, and refused if the event moved on before approval.

use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, Duration, OffsetDateTime, Time, UtcOffset};

use super::calendar::API;
use super::GoogleError;

const INVALID_ARGS: &str = "Invalid arguments.";
pub const CHANGED_MSG: &str = "The event changed since this card was made. Ask again.";
pub const UNCLEAR_MSG: &str = "May have been changed. Check your calendar.";
const ONE: &str = "only this one";
const SERIES: &str = "the whole series";
const MAX_GUESTS: usize = 50;
const MAX_DAYS: i64 = 14;

pub fn event_url(calendar_id: &str, event_id: &str, send_updates: Option<bool>) -> String {
    let mut url = reqwest::Url::parse(API).expect("valid");
    url.path_segments_mut().expect("has path").extend([
        "calendars",
        calendar_id,
        "events",
        event_id,
    ]);
    if let Some(notify) = send_updates {
        url.query_pairs_mut()
            .append_pair("sendUpdates", if notify { "all" } else { "none" });
    }
    url.into()
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub account_id: String,
    pub calendar_id: String,
    pub event_id: String,
    /// "one" or "series", needed for a repeating event.
    pub scope: Option<String>,
    pub title: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub location: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub add_guests: Vec<String>,
    #[serde(default)]
    pub remove_guests: Vec<String>,
}

impl Request {
    fn changes_something(&self) -> bool {
        self.title.is_some()
            || self.start.is_some()
            || self.end.is_some()
            || self.location.is_some()
            || self.description.is_some()
            || !self.add_guests.is_empty()
            || !self.remove_guests.is_empty()
    }
}

/// What the card shows, and exactly what an approval does.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Action {
    pub account_id: String,
    pub account: String,
    pub calendar_id: String,
    /// The single event, or the series when the whole series is meant.
    pub event_id: String,
    pub etag: String,
    pub event: String,
    pub when: String,
    /// Empty for an event that does not repeat.
    pub which: String,
    /// Guests Google will email.
    pub notified: Vec<String>,
    /// The PATCH body; absent when deleting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Value>,
}

impl Action {
    pub fn summary(&self) -> String {
        let verb = if self.changes.is_some() {
            "Change"
        } else {
            "Delete"
        };
        let mut out = format!("{verb} \"{}\" ({})", self.event, self.when);
        if !self.which.is_empty() {
            out.push_str(&format!(", {}", self.which));
        }
        if !self.notified.is_empty() {
            out.push_str(&format!(". Notifies {}", self.notified.join(", ")));
        }
        out
    }
}

fn guests(event: &Value) -> Vec<Value> {
    event["attendees"].as_array().cloned().unwrap_or_default()
}

fn email(guest: &Value) -> &str {
    guest["email"].as_str().unwrap_or_default()
}

/// One end of an event: a date for all-day events, else an instant.
#[derive(Clone, Copy)]
enum Point {
    Day(Date),
    At(OffsetDateTime),
}

impl Point {
    fn read(v: &Value) -> Option<Point> {
        if let Some(day) = v["date"].as_str() {
            return Date::parse(day, &Iso8601::DATE).ok().map(Point::Day);
        }
        OffsetDateTime::parse(v["dateTime"].as_str()?, &Rfc3339)
            .ok()
            .map(Point::At)
    }

    fn parse(text: &str, all_day: bool) -> Result<Point, String> {
        if all_day {
            // The ISO parser ignores a time after the date, so check the length.
            Date::parse(text, &Iso8601::DATE)
                .ok()
                .filter(|_| text.len() == 10)
                .map(Point::Day)
                .ok_or_else(|| "This is an all-day event: give YYYY-MM-DD dates.".to_string())
        } else {
            OffsetDateTime::parse(text, &Rfc3339)
                .map(Point::At)
                .map_err(|_| "Give an RFC 3339 time with a timezone offset.".to_string())
        }
    }

    fn minus(self, other: Point) -> Option<Duration> {
        match (self, other) {
            (Point::Day(a), Point::Day(b)) => Some(a - b),
            (Point::At(a), Point::At(b)) => Some(a - b),
            _ => None,
        }
    }

    fn plus(self, by: Duration) -> Option<Point> {
        match self {
            Point::Day(d) => d.checked_add(by).map(Point::Day),
            Point::At(t) => t.checked_add(by).map(Point::At),
        }
    }

    /// The Calendar API form, keeping the event's time zone name.
    fn body(self, old: &Value) -> Option<Value> {
        let mut out = Map::new();
        match self {
            Point::Day(d) => out.insert("date".into(), json!(d.to_string())),
            Point::At(t) => out.insert("dateTime".into(), json!(t.format(&Rfc3339).ok()?)),
        };
        if let Some(zone) = old["timeZone"].as_str() {
            out.insert("timeZone".into(), json!(zone));
        }
        Some(Value::Object(out))
    }
}

fn new_times(request: &Request, shown: &Value, target: &Value) -> Result<(Value, Value), String> {
    let bad = || "That event's time couldn't be read.".to_string();
    let old_start = Point::read(&shown["start"]).ok_or_else(bad)?;
    let old_end = Point::read(&shown["end"]).ok_or_else(bad)?;
    let all_day = matches!(old_start, Point::Day(_));
    let length = old_end.minus(old_start).ok_or_else(bad)?;
    let start = match &request.start {
        Some(text) => Point::parse(text, all_day)?,
        None => old_start,
    };
    let end = match &request.end {
        Some(text) => Point::parse(text, all_day)?,
        None => start.plus(length).ok_or_else(bad)?,
    };
    let new_length = end.minus(start).ok_or_else(bad)?;
    if new_length <= Duration::ZERO {
        return Err("The event must end after it starts.".to_string());
    }
    if new_length > Duration::days(MAX_DAYS) {
        return Err("An event cannot be longer than 14 days.".to_string());
    }
    // For a series, move its first date by as much as this one moves.
    let shift = start.minus(old_start).ok_or_else(bad)?;
    let first = Point::read(&target["start"]).ok_or_else(bad)?;
    let start = first.plus(shift).ok_or_else(bad)?;
    let end = start.plus(new_length).ok_or_else(bad)?;
    Ok((
        start.body(&target["start"]).ok_or_else(bad)?,
        end.body(&target["end"]).ok_or_else(bad)?,
    ))
}

fn failed(e: GoogleError) -> String {
    match e {
        GoogleError::Forbidden => {
            "Google refused: this account may not change that event.".to_string()
        }
        GoogleError::Gone => "That event no longer exists.".to_string(),
        e => crate::commands::google::map_google_err(e).to_string(),
    }
}

fn when_text(event: &Value) -> String {
    let side = |v: &Value| {
        v["date"]
            .as_str()
            .or_else(|| v["dateTime"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    format!("{} to {}", side(&event["start"]), side(&event["end"]))
}

/// Reads the event and builds the change or delete the owner will be shown.
pub async fn draft<F, Fut>(
    request: Request,
    delete: bool,
    account: &str,
    get: F,
) -> Result<Action, String>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    if request.calendar_id.is_empty() || request.event_id.is_empty() {
        return Err(INVALID_ARGS.to_string());
    }
    if delete == request.changes_something() {
        return Err(if delete {
            INVALID_ARGS.to_string()
        } else {
            "Say what to change.".to_string()
        });
    }
    let read = |id: &str| get(event_url(&request.calendar_id, id, None));
    let shown = read(&request.event_id).await.map_err(failed)?;
    if shown["status"] == "cancelled" {
        return Err("That event no longer exists.".to_string());
    }
    let series = shown["recurringEventId"].as_str().map(str::to_string);
    let repeats = series.is_some() || shown["recurrence"].is_array();
    let which = match (repeats, request.scope.as_deref()) {
        (false, _) => "",
        (true, Some("one")) if series.is_some() => ONE,
        (true, Some("series")) => SERIES,
        (true, _) => {
            return Err(
                "This event repeats. Ask the owner: only this one (scope \"one\") or the whole series (scope \"series\")?"
                    .to_string(),
            )
        }
    };
    let (target_id, target) = match series {
        Some(id) if which == SERIES => {
            let master = read(&id).await.map_err(failed)?;
            (id, master)
        }
        _ => (request.event_id.clone(), shown.clone()),
    };
    let etag = target["etag"]
        .as_str()
        .ok_or_else(|| "That event couldn't be read.".to_string())?
        .to_string();

    let old_guests = guests(&target);
    let mut changes = Map::new();
    if !delete {
        if let Some(title) = request.title.as_deref().map(str::trim) {
            if title.is_empty() || title.chars().count() > 200 {
                return Err("Event title must be 1 to 200 characters.".to_string());
            }
            changes.insert("summary".into(), json!(title));
        }
        if request.start.is_some() || request.end.is_some() {
            let (start, end) = new_times(&request, &shown, &target)?;
            changes.insert("start".into(), start);
            changes.insert("end".into(), end);
        }
        if let Some(location) = &request.location {
            if location.chars().count() > 300 {
                return Err("Location is too long.".to_string());
            }
            changes.insert("location".into(), json!(location));
        }
        if let Some(description) = &request.description {
            if description.chars().count() > 4_000 {
                return Err("Notes are too long.".to_string());
            }
            changes.insert("description".into(), json!(description));
        }
        if !request.add_guests.is_empty() || !request.remove_guests.is_empty() {
            let has = |list: &[String], address: &str| {
                list.iter().any(|a| a.eq_ignore_ascii_case(address))
            };
            let mut list: Vec<Value> = old_guests
                .iter()
                .filter(|g| !has(&request.remove_guests, email(g)))
                .cloned()
                .collect();
            for address in &request.add_guests {
                if !crate::assistant::tools::is_valid_email(address) {
                    return Err(format!("\"{address}\" is not an email address."));
                }
                if !list.iter().any(|g| email(g).eq_ignore_ascii_case(address)) {
                    list.push(json!({ "email": address }));
                }
            }
            if list.len() > MAX_GUESTS {
                return Err("Too many guests.".to_string());
            }
            changes.insert("attendees".into(), Value::Array(list));
        }
    }

    let mut notified: Vec<String> = old_guests
        .iter()
        .filter(|g| g["self"] != true && g["resource"] != true)
        .map(|g| email(g).to_string())
        .collect();
    for address in &request.add_guests {
        if !notified.iter().any(|n| n.eq_ignore_ascii_case(address)) {
            notified.push(address.clone());
        }
    }
    notified.retain(|n| !n.is_empty() && !n.eq_ignore_ascii_case(account));

    Ok(Action {
        account_id: request.account_id.clone(),
        account: account.to_string(),
        calendar_id: request.calendar_id.clone(),
        event_id: target_id,
        etag,
        event: crate::assistant::triage::clean_line_max(
            shown["summary"].as_str().unwrap_or("(No title)"),
            200,
        ),
        when: when_text(&shown),
        which: which.to_string(),
        notified,
        changes: (!delete).then_some(Value::Object(changes)),
    })
}

/// Reads the event again, then changes or deletes it once.
pub async fn run<G, GFut, S, SFut>(action: &Action, get: G, send: S) -> Result<String, String>
where
    G: FnOnce(String) -> GFut,
    GFut: Future<Output = Result<Value, GoogleError>>,
    S: FnOnce(reqwest::Method, String, Option<Value>) -> SFut,
    SFut: Future<Output = Result<Value, GoogleError>>,
{
    let now = get(event_url(&action.calendar_id, &action.event_id, None))
        .await
        .map_err(failed)?;
    if now["etag"].as_str() != Some(action.etag.as_str()) || now["status"] == "cancelled" {
        return Err(CHANGED_MSG.to_string());
    }
    let url = event_url(
        &action.calendar_id,
        &action.event_id,
        Some(!action.notified.is_empty()),
    );
    let (method, done) = match action.changes {
        Some(_) => (reqwest::Method::PATCH, "Event changed."),
        None => (reqwest::Method::DELETE, "Event deleted."),
    };
    match send(method, url, action.changes.clone()).await {
        Ok(_) => Ok(done.to_string()),
        Err(GoogleError::Network | GoogleError::Server | GoogleError::Malformed) => {
            Err(UNCLEAR_MSG.to_string())
        }
        Err(e) => Err(failed(e)),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slot {
    pub day: String,
    pub from: String,
    pub to: String,
}

fn clock(t: OffsetDateTime) -> String {
    format!("{:02}:{:02}", t.hour(), t.minute())
}

/// Gaps of at least `minutes` between the busy times, inside `open` to `close`
/// on each day from `first` to `last`, in the owner's offset.
pub fn free_slots(
    busy: &[(OffsetDateTime, OffsetDateTime)],
    (first, last): (Date, Date),
    (open, close): (Time, Time),
    offset: UtcOffset,
    not_before: OffsetDateTime,
    minutes: i64,
) -> Vec<Slot> {
    let mut busy: Vec<_> = busy.to_vec();
    busy.sort();
    let mut out = Vec::new();
    let mut day = first;
    while day <= last {
        let end = day.with_time(close).assume_offset(offset);
        let mut free_from = day.with_time(open).assume_offset(offset).max(not_before);
        let mut gap = |from: OffsetDateTime, to: OffsetDateTime| {
            if to - from >= Duration::minutes(minutes) {
                out.push(Slot {
                    day: day.to_string(),
                    from: clock(from.to_offset(offset)),
                    to: clock(to.to_offset(offset)),
                });
            }
        };
        for (start, stop) in &busy {
            if *stop <= free_from || *start >= end {
                continue;
            }
            gap(free_from, (*start).min(end));
            free_from = free_from.max(*stop);
        }
        gap(free_from, end);
        let Some(next) = day.next_day() else { break };
        day = next;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use time::macros::{date, datetime, offset, time};

    fn instance() -> Value {
        json!({
            "id": "abc_1", "etag": "\"1\"", "recurringEventId": "abc", "summary": "Standup",
            "start": { "dateTime": "2027-01-12T10:00:00+06:00", "timeZone": "Asia/Dhaka" },
            "end": { "dateTime": "2027-01-12T10:30:00+06:00", "timeZone": "Asia/Dhaka" },
            "attendees": [
                { "email": "me@x.example", "self": true },
                { "email": "ann@x.example", "responseStatus": "accepted" }
            ]
        })
    }

    fn master() -> Value {
        json!({
            "id": "abc", "etag": "\"9\"", "summary": "Standup", "recurrence": ["RRULE:FREQ=WEEKLY"],
            "start": { "dateTime": "2027-01-05T10:00:00+06:00", "timeZone": "Asia/Dhaka" },
            "end": { "dateTime": "2027-01-05T10:30:00+06:00", "timeZone": "Asia/Dhaka" }
        })
    }

    fn read(url: String) -> std::future::Ready<Result<Value, GoogleError>> {
        std::future::ready(Ok(if url.ends_with("/abc") {
            master()
        } else {
            instance()
        }))
    }

    fn request(scope: Option<&str>) -> Request {
        Request {
            account_id: "a1".into(),
            calendar_id: "c1".into(),
            event_id: "abc_1".into(),
            scope: scope.map(str::to_string),
            start: Some("2027-01-12T11:00:00+06:00".into()),
            ..Request::default()
        }
    }

    #[tokio::test]
    async fn a_repeating_event_needs_one_or_the_series() {
        assert!(draft(request(None), false, "me@x.example", read)
            .await
            .unwrap_err()
            .contains("repeats"));

        let one = draft(request(Some("one")), false, "me@x.example", read)
            .await
            .unwrap();
        assert_eq!((one.event_id.as_str(), one.which.as_str()), ("abc_1", ONE));
        let changes = one.changes.clone().unwrap();
        assert_eq!(changes["start"]["dateTime"], "2027-01-12T11:00:00+06:00");
        assert_eq!(changes["end"]["dateTime"], "2027-01-12T11:30:00+06:00");
        assert_eq!(one.notified, ["ann@x.example"]);

        let all = draft(request(Some("series")), false, "me@x.example", read)
            .await
            .unwrap();
        assert_eq!((all.event_id.as_str(), all.etag.as_str()), ("abc", "\"9\""));
        // The series keeps its first date and only moves by the hour.
        assert_eq!(
            all.changes.unwrap()["start"]["dateTime"],
            "2027-01-05T11:00:00+06:00"
        );
    }

    #[tokio::test]
    async fn a_changed_event_is_left_alone_and_an_unclear_failure_says_so() {
        let action = draft(request(Some("one")), false, "me@x.example", read)
            .await
            .unwrap();
        let mut changed = instance();
        changed["etag"] = json!("\"2\"");
        let err = run(
            &action,
            |_| std::future::ready(Ok(changed)),
            |_, _, _| async { panic!("nothing may be sent") },
        )
        .await
        .unwrap_err();
        assert_eq!(err, CHANGED_MSG);

        let sent = Mutex::new(Vec::new());
        let err = run(&action, read, |method, url, body| {
            sent.lock().unwrap().push((method, url, body));
            std::future::ready(Err(GoogleError::Network))
        })
        .await
        .unwrap_err();
        assert_eq!(err, UNCLEAR_MSG);
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, reqwest::Method::PATCH);
        assert!(sent[0].1.ends_with("/events/abc_1?sendUpdates=all"));
    }

    #[tokio::test]
    async fn an_all_day_event_takes_dates_and_deleting_has_no_body() {
        let all_day = |_| {
            std::future::ready(Ok(json!({
                "etag": "\"1\"", "summary": "Leave",
                "start": { "date": "2027-02-01" }, "end": { "date": "2027-02-03" }
            })))
        };
        let mut moved = request(None);
        moved.start = Some("2027-02-08".into());
        let action = draft(moved, false, "me@x.example", all_day).await.unwrap();
        let changes = action.changes.unwrap();
        assert_eq!(changes["start"], json!({ "date": "2027-02-08" }));
        assert_eq!(changes["end"], json!({ "date": "2027-02-10" }));
        assert!(draft(request(None), false, "me@x.example", all_day)
            .await
            .is_err());

        let mut gone = request(None);
        gone.start = None;
        let action = draft(gone, true, "me@x.example", all_day).await.unwrap();
        assert_eq!(
            action.summary(),
            "Delete \"Leave\" (2027-02-01 to 2027-02-03)"
        );
        let done = run(&action, all_day, |method, url, body| {
            assert_eq!(method, reqwest::Method::DELETE);
            assert!(url.ends_with("sendUpdates=none") && body.is_none());
            std::future::ready(Ok(Value::Null))
        })
        .await;
        assert_eq!(done.unwrap(), "Event deleted.");
    }

    #[test]
    fn free_time_is_what_the_busy_times_leave() {
        let busy = [
            (
                datetime!(2027-01-05 04:00 UTC),
                datetime!(2027-01-05 05:00 UTC),
            ),
            (
                datetime!(2027-01-05 04:30 UTC),
                datetime!(2027-01-05 06:00 UTC),
            ),
        ];
        let slots = free_slots(
            &busy,
            (date!(2027 - 01 - 05), date!(2027 - 01 - 06)),
            (time!(9:00), time!(13:00)),
            offset!(+6),
            datetime!(2027-01-01 00:00 UTC),
            60,
        );
        let text: Vec<String> = slots
            .iter()
            .map(|s| format!("{} {}-{}", s.day, s.from, s.to))
            .collect();
        assert_eq!(
            text,
            [
                "2027-01-05 09:00-10:00",
                "2027-01-05 12:00-13:00",
                "2027-01-06 09:00-13:00"
            ]
        );
    }
}
