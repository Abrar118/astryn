//! Google Classroom (read-only): request URLs, course-id checks, UTC due-date
//! conversion to Asia/Dhaka, and compact summaries/details for the assistant.
//! Pure functions only; network calls live in `agent_tools::classroom`.

use std::cmp::Reverse;
use std::collections::HashMap;

use serde_json::{json, Value};
use time::{Date, Duration, Month, OffsetDateTime, Time, UtcOffset};

use super::calendar::parse_instant;
use super::drive;

const API: &str = "https://classroom.googleapis.com/v1";
const OPEN_WINDOW_DAYS: i64 = 60;
const GRADED_WINDOW_DAYS: i64 = 14;
const SUMMARY_ANNOUNCEMENTS: usize = 3;
const DETAIL_WORK: usize = 30;
const DETAIL_ANNOUNCEMENTS: usize = 10;
const DETAIL_MATERIALS: usize = 10;
const SUMMARY_ANNOUNCEMENT_CHARS: usize = 300;
const DETAIL_DESCRIPTION_CHARS: usize = 1_000;
const DETAIL_ANNOUNCEMENT_CHARS: usize = 1_500;

/// Course ids that are safe to place in a Classroom API URL path.
pub fn is_course_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn url_with(path: &[&str], params: &[(&str, &str)]) -> String {
    let mut url = reqwest::Url::parse(API).expect("valid");
    url.path_segments_mut().expect("has path").extend(path);
    if !params.is_empty() {
        let mut q = url.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
    }
    url.to_string()
}

pub fn courses_url(page_token: Option<&str>) -> String {
    // `studentId=me` leaves out classes the owner teaches: their work would all look "open".
    let mut params = vec![
        ("studentId", "me"),
        ("courseStates", "ACTIVE"),
        ("pageSize", "50"),
    ];
    if let Some(t) = page_token {
        params.push(("pageToken", t));
    }
    url_with(&["courses"], &params)
}

pub fn course_url(course_id: &str) -> String {
    url_with(&["courses", course_id], &[])
}

pub fn work_url(course_id: &str) -> String {
    url_with(
        &["courses", course_id, "courseWork"],
        &[("orderBy", "updateTime desc"), ("pageSize", "30")],
    )
}

pub fn submissions_url(course_id: &str, page_token: Option<&str>) -> String {
    let mut params = vec![("userId", "me"), ("pageSize", "100")];
    if let Some(t) = page_token {
        params.push(("pageToken", t));
    }
    url_with(
        &[
            "courses",
            course_id,
            "courseWork",
            "-",
            "studentSubmissions",
        ],
        &params,
    )
}

pub fn announcements_url(course_id: &str, n: usize) -> String {
    let size = n.to_string();
    url_with(
        &["courses", course_id, "announcements"],
        &[("orderBy", "updateTime desc"), ("pageSize", &size)],
    )
}

pub fn materials_url(course_id: &str, n: usize) -> String {
    let size = n.to_string();
    url_with(
        &["courses", course_id, "courseWorkMaterials"],
        &[("orderBy", "updateTime desc"), ("pageSize", &size)],
    )
}

/// Classroom `dueDate` + optional `dueTime` (both UTC). Without `dueTime`, uses
/// 23:59 UTC of that day; invalid dates or times return `None`.
pub fn due(v: &Value) -> Option<OffsetDateTime> {
    let date_obj = v.get("dueDate")?.as_object()?;
    let year = i32::try_from(date_obj.get("year")?.as_i64()?).ok()?;
    let month_num = u8::try_from(date_obj.get("month")?.as_u64()?).ok()?;
    let month = Month::try_from(month_num).ok()?;
    let day = u8::try_from(date_obj.get("day")?.as_u64()?).ok()?;
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let (hour, minute) = match v.get("dueTime") {
        None | Some(Value::Null) => (23u8, 59u8),
        Some(Value::Object(map)) => {
            let h = match map.get("hours") {
                None | Some(Value::Null) => 0u8,
                Some(x) => u8::try_from(x.as_u64()?).ok()?,
            };
            let m = match map.get("minutes") {
                None | Some(Value::Null) => 0u8,
                Some(x) => u8::try_from(x.as_u64()?).ok()?,
            };
            (h, m)
        }
        Some(_) => return None,
    };
    let time = Time::from_hms(hour, minute, 0).ok()?;
    Some(date.with_time(time).assume_utc())
}

/// Asia/Dhaka (UTC+6, no DST) formatted as `"YYYY-MM-DD HH:MM"`.
fn format_dhaka(t: OffsetDateTime) -> String {
    let local = t.to_offset(UtcOffset::from_hms(6, 0, 0).expect("valid offset"));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.year(),
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute(),
    )
}

fn cut_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].to_string(),
        None => s.to_string(),
    }
}

fn opt_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn parse_time(v: &Value, key: &str) -> Option<OffsetDateTime> {
    opt_str(v, key).and_then(parse_instant)
}

fn posted_dhaka(v: &Value) -> Option<String> {
    parse_time(v, "creationTime")
        .or_else(|| parse_time(v, "updateTime"))
        .map(format_dhaka)
}

fn safe_link(v: &Value) -> Option<String> {
    opt_str(v, "alternateLink").and_then(drive::safe_web_link)
}

fn num_field(v: &Value, key: &str) -> Value {
    v.get(key)
        .filter(|n| n.is_number())
        .cloned()
        .unwrap_or(Value::Null)
}

fn index_submissions(submissions: &[Value]) -> HashMap<&str, &Value> {
    let mut by_work: HashMap<&str, &Value> = HashMap::new();
    for sub in submissions {
        let Some(work_id) = opt_str(sub, "courseWorkId") else {
            continue;
        };
        let replace = match by_work.get(work_id) {
            None => true,
            Some(existing) => parse_time(sub, "updateTime") > parse_time(existing, "updateTime"),
        };
        if replace {
            by_work.insert(work_id, sub);
        }
    }
    by_work
}

/// Compact overview of one active course for `list_classroom`.
pub fn summary(
    course: &Value,
    work: &[Value],
    submissions: &[Value],
    announcements: &[Value],
    now: OffsetDateTime,
) -> Value {
    let sub_by_work = index_submissions(submissions);
    let mut work_by_id: HashMap<&str, &Value> = HashMap::new();
    for item in work {
        if let Some(id) = opt_str(item, "id") {
            work_by_id.insert(id, item);
        }
    }

    let open_cutoff = now - Duration::days(OPEN_WINDOW_DAYS);
    let mut open: Vec<(Option<OffsetDateTime>, &str, Value)> = Vec::new();
    for item in work {
        if !matches!(opt_str(item, "state"), Some("PUBLISHED") | None) {
            continue;
        }
        let sub = opt_str(item, "id").and_then(|id| sub_by_work.get(id).copied());
        let state = sub.and_then(|s| opt_str(s, "state"));
        if matches!(state, Some("TURNED_IN" | "RETURNED")) {
            continue;
        }
        let due_at = due(item);
        let in_window = match due_at {
            Some(d) => d >= open_cutoff,
            None => parse_time(item, "updateTime").is_some_and(|u| u >= open_cutoff),
        };
        if !in_window {
            continue;
        }
        let title = opt_str(item, "title").unwrap_or("(Untitled)");
        let overdue = due_at.is_some_and(|d| d < now);
        let late = sub
            .and_then(|s| s.get("late").and_then(Value::as_bool))
            .unwrap_or(false);
        open.push((
            due_at,
            title,
            json!({
                "title": title,
                "due": due_at.map(format_dhaka),
                "overdue": overdue,
                "late": late,
                "state": state,
                "maxPoints": num_field(item, "maxPoints"),
                "link": safe_link(item),
            }),
        ));
    }
    open.sort_by(|a, b| (a.0.is_none(), a.0, a.1).cmp(&(b.0.is_none(), b.0, b.1)));
    let open_work: Vec<Value> = open.into_iter().map(|(_, _, v)| v).collect();

    let graded_cutoff = now - Duration::days(GRADED_WINDOW_DAYS);
    let mut graded: Vec<(OffsetDateTime, Value)> = Vec::new();
    for sub in submissions {
        let Some(grade) = sub.get("assignedGrade").filter(|g| g.is_number()) else {
            continue;
        };
        let Some(updated_at) = parse_time(sub, "updateTime") else {
            continue;
        };
        if updated_at < graded_cutoff {
            continue;
        }
        let item = opt_str(sub, "courseWorkId").and_then(|id| work_by_id.get(id).copied());
        let link = safe_link(sub).or_else(|| item.and_then(safe_link));
        graded.push((
            updated_at,
            json!({
                "title": item.and_then(|w| opt_str(w, "title")).unwrap_or("(Untitled)"),
                "grade": grade,
                "maxPoints": item.map(|w| num_field(w, "maxPoints")).unwrap_or(Value::Null),
                "link": link,
            }),
        ));
    }
    graded.sort_by_key(|(t, _)| Reverse(*t));
    let recently_graded: Vec<Value> = graded.into_iter().map(|(_, v)| v).collect();

    let mut anns: Vec<&Value> = announcements.iter().collect();
    anns.sort_by_key(|a| {
        Reverse(parse_time(a, "updateTime").or_else(|| parse_time(a, "creationTime")))
    });
    let ann_out: Vec<Value> = anns
        .into_iter()
        .take(SUMMARY_ANNOUNCEMENTS)
        .map(|a| {
            json!({
                "text": opt_str(a, "text")
                    .map(|t| cut_chars(t, SUMMARY_ANNOUNCEMENT_CHARS))
                    .unwrap_or_default(),
                "posted": posted_dhaka(a),
                "link": safe_link(a),
            })
        })
        .collect();

    json!({
        "courseId": opt_str(course, "id"),
        "name": opt_str(course, "name").unwrap_or("(Untitled course)"),
        "section": opt_str(course, "section"),
        "link": safe_link(course),
        "openWork": open_work,
        "recentlyGraded": recently_graded,
        "announcements": ann_out,
    })
}

/// Full view of one course for `get_classroom_course`.
pub fn details(
    course: &Value,
    work: &[Value],
    submissions: &[Value],
    announcements: &[Value],
    materials: &[Value],
) -> Value {
    let sub_by_work = index_submissions(submissions);

    let mut work_sorted: Vec<&Value> = work.iter().collect();
    work_sorted.sort_by_key(|w| Reverse(parse_time(w, "updateTime")));
    let work_out: Vec<Value> = work_sorted
        .into_iter()
        .take(DETAIL_WORK)
        .map(|w| {
            let sub = opt_str(w, "id").and_then(|id| sub_by_work.get(id).copied());
            json!({
                "title": opt_str(w, "title").unwrap_or("(Untitled)"),
                "description": opt_str(w, "description")
                    .map(|d| cut_chars(d, DETAIL_DESCRIPTION_CHARS))
                    .unwrap_or_default(),
                "due": due(w).map(format_dhaka),
                "state": sub.and_then(|s| opt_str(s, "state")),
                "grade": sub.map(|s| num_field(s, "assignedGrade")).unwrap_or(Value::Null),
                "maxPoints": num_field(w, "maxPoints"),
                "link": safe_link(w),
            })
        })
        .collect();

    let mut anns: Vec<&Value> = announcements.iter().collect();
    anns.sort_by_key(|a| {
        Reverse(parse_time(a, "updateTime").or_else(|| parse_time(a, "creationTime")))
    });
    let ann_out: Vec<Value> = anns
        .into_iter()
        .take(DETAIL_ANNOUNCEMENTS)
        .map(|a| {
            json!({
                "text": opt_str(a, "text")
                    .map(|t| cut_chars(t, DETAIL_ANNOUNCEMENT_CHARS))
                    .unwrap_or_default(),
                "posted": posted_dhaka(a),
                "link": safe_link(a),
            })
        })
        .collect();

    let mut mats: Vec<&Value> = materials.iter().collect();
    mats.sort_by_key(|m| {
        Reverse(parse_time(m, "updateTime").or_else(|| parse_time(m, "creationTime")))
    });
    let mat_out: Vec<Value> = mats
        .into_iter()
        .take(DETAIL_MATERIALS)
        .map(|m| {
            json!({
                "title": opt_str(m, "title").unwrap_or("(Untitled)"),
                "description": opt_str(m, "description")
                    .map(|d| cut_chars(d, DETAIL_DESCRIPTION_CHARS))
                    .unwrap_or_default(),
                "posted": posted_dhaka(m),
                "link": safe_link(m),
            })
        })
        .collect();

    json!({
        "courseId": opt_str(course, "id"),
        "name": opt_str(course, "name").unwrap_or("(Untitled course)"),
        "section": opt_str(course, "section"),
        "link": safe_link(course),
        "work": work_out,
        "announcements": ann_out,
        "materials": mat_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> OffsetDateTime {
        parse_instant("2027-01-01T12:00:00Z").unwrap()
    }

    #[test]
    fn course_ids_and_urls_are_validated_and_well_formed() {
        assert!(is_course_id("1234567890"));
        assert!(is_course_id("Abc_def-9"));
        assert!(is_course_id(&"a".repeat(64)));
        for bad in ["", "a b", "a/b", "a'b", "../x", "a?b=1"] {
            assert!(!is_course_id(bad), "{bad}");
        }
        assert!(!is_course_id(&"a".repeat(65)));

        let courses = courses_url(Some("p2"));
        assert!(courses.starts_with("https://classroom.googleapis.com/v1/courses?"));
        assert!(courses.contains("studentId=me"));
        assert!(courses.contains("courseStates=ACTIVE"));
        assert!(courses.contains("pageSize=50"));
        assert!(courses.contains("pageToken=p2"));
        assert!(crate::google::client::is_google_api_url(&courses));

        assert_eq!(
            course_url("c1"),
            "https://classroom.googleapis.com/v1/courses/c1"
        );
        let work = work_url("c1");
        assert!(work.contains("/courses/c1/courseWork?"));
        assert!(work.contains("orderBy=updateTime+desc"));
        assert!(work.contains("pageSize=30"));

        let subs = submissions_url("c1", Some("s2"));
        assert!(subs.contains("/courses/c1/courseWork/-/studentSubmissions?"));
        assert!(subs.contains("userId=me"));
        assert!(subs.contains("pageSize=100"));
        assert!(subs.contains("pageToken=s2"));

        let anns = announcements_url("c1", 10);
        assert!(anns.contains("/courses/c1/announcements?"));
        assert!(anns.contains("orderBy=updateTime+desc"));
        assert!(anns.contains("pageSize=10"));

        let mats = materials_url("c1", 10);
        assert!(mats.contains("/courses/c1/courseWorkMaterials?"));
        assert!(mats.contains("orderBy=updateTime+desc"));
        assert!(mats.contains("pageSize=10"));
    }

    #[test]
    fn due_converts_utc_with_or_without_time_and_rejects_invalid_dates() {
        let with_time = due(&json!({
            "dueDate": { "year": 2027, "month": 1, "day": 2 },
            "dueTime": { "hours": 18, "minutes": 30 }
        }))
        .unwrap();
        assert_eq!(format_dhaka(with_time), "2027-01-03 00:30");

        let partial_time = due(&json!({
            "dueDate": { "year": 2027, "month": 1, "day": 2 },
            "dueTime": { "hours": 14 }
        }))
        .unwrap();
        assert_eq!(format_dhaka(partial_time), "2027-01-02 20:00");

        let without_time = due(&json!({
            "dueDate": { "year": 2027, "month": 1, "day": 2 }
        }))
        .unwrap();
        assert_eq!(format_dhaka(without_time), "2027-01-03 05:59");

        for bad in [
            json!({}),
            json!({ "dueDate": { "year": 2027, "month": 2, "day": 30 } }),
            json!({ "dueDate": { "year": 2027, "month": 13, "day": 1 } }),
            json!({
                "dueDate": { "year": 2027, "month": 1, "day": 2 },
                "dueTime": { "hours": 24 }
            }),
            json!({
                "dueDate": { "year": 2027, "month": 1, "day": 2 },
                "dueTime": "bad"
            }),
        ] {
            assert_eq!(due(&bad), None, "{bad}");
        }
    }

    #[test]
    fn summary_filters_open_work_graded_and_announcements() {
        let course = json!({
            "id": "c1",
            "name": "Algorithms",
            "section": "Sec A",
            "alternateLink": "https://classroom.google.com/c/c1"
        });
        let work = vec![
            // Overdue, missing submission -> open & overdue.
            json!({
                "id": "w_overdue",
                "title": "Lab 1",
                "state": "PUBLISHED",
                "dueDate": { "year": 2026, "month": 12, "day": 20 },
                "dueTime": { "hours": 10, "minutes": 0 },
                "maxPoints": 10,
                "alternateLink": "https://classroom.google.com/w/1"
            }),
            // Turned in -> excluded.
            json!({
                "id": "w_done",
                "title": "Done",
                "state": "PUBLISHED",
                "dueDate": { "year": 2027, "month": 1, "day": 5 }
            }),
            // Returned -> excluded.
            json!({
                "id": "w_ret",
                "title": "Returned",
                "state": "PUBLISHED",
                "dueDate": { "year": 2027, "month": 1, "day": 6 }
            }),
            // Draft -> excluded.
            json!({
                "id": "w_draft",
                "title": "Draft",
                "state": "DRAFT",
                "dueDate": { "year": 2027, "month": 1, "day": 6 }
            }),
            // Due > 60 days ago -> excluded.
            json!({
                "id": "w_too_old",
                "title": "Old due",
                "state": "PUBLISHED",
                "dueDate": { "year": 2026, "month": 10, "day": 1 }
            }),
            // No due date, updated > 60 days ago -> excluded.
            json!({
                "id": "w_old_nodue",
                "title": "Old no due",
                "state": "PUBLISHED",
                "updateTime": "2026-10-01T00:00:00Z"
            }),
            // No due date, updated within 60 days -> open, sorted last.
            json!({
                "id": "w_nodue",
                "title": "Reading",
                "state": "PUBLISHED",
                "updateTime": "2026-12-15T00:00:00Z",
                "alternateLink": "https://evil.example/phish"
            }),
            // Upcoming, NEW submission -> open, not overdue.
            json!({
                "id": "w_future",
                "title": "Lab 2",
                "state": "PUBLISHED",
                "dueDate": { "year": 2027, "month": 1, "day": 10 }
            }),
        ];
        let subs = vec![
            json!({ "courseWorkId": "w_done", "state": "TURNED_IN" }),
            json!({
                "courseWorkId": "w_ret",
                "state": "RETURNED",
                "assignedGrade": 9.5,
                "updateTime": "2026-12-28T00:00:00Z",
                "alternateLink": "https://classroom.google.com/s/ret"
            }),
            // Graded > 14 days ago -> excluded from recentlyGraded.
            json!({
                "courseWorkId": "w_too_old",
                "state": "RETURNED",
                "assignedGrade": 8,
                "updateTime": "2026-12-01T00:00:00Z"
            }),
            json!({ "courseWorkId": "w_future", "state": "NEW", "late": true }),
        ];
        let long_text = "é".repeat(350);
        let anns = vec![
            json!({ "text": "oldest", "creationTime": "2026-12-01T00:00:00Z" }),
            json!({ "text": "a2", "creationTime": "2026-12-20T00:00:00Z" }),
            json!({ "text": long_text, "creationTime": "2026-12-25T00:00:00Z" }),
            json!({ "text": "a3", "creationTime": "2026-12-22T00:00:00Z" }),
        ];

        let out = summary(&course, &work, &subs, &anns, now());
        assert_eq!(out["courseId"], "c1");
        assert_eq!(out["link"], "https://classroom.google.com/c/c1");

        let open = out["openWork"].as_array().unwrap();
        let titles: Vec<&str> = open.iter().map(|w| w["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Lab 1", "Lab 2", "Reading"]);
        assert_eq!(open[0]["overdue"], true);
        assert_eq!(open[0]["due"], "2026-12-20 16:00");
        assert!(open[0]["state"].is_null());
        assert_eq!(open[1]["overdue"], false);
        assert_eq!(open[1]["late"], true);
        assert_eq!(open[1]["due"], "2027-01-11 05:59");
        assert!(open[2]["due"].is_null());
        assert!(open[2]["link"].is_null()); // unsafe link dropped

        let graded = out["recentlyGraded"].as_array().unwrap();
        assert_eq!(graded.len(), 1);
        assert_eq!(graded[0]["title"], "Returned");
        assert_eq!(graded[0]["grade"], 9.5);
        assert_eq!(graded[0]["link"], "https://classroom.google.com/s/ret");

        let ann = out["announcements"].as_array().unwrap();
        assert_eq!(ann.len(), 3);
        assert_eq!(ann[0]["text"].as_str().unwrap().chars().count(), 300);
        assert_eq!(ann[1]["text"], "a3");
        assert_eq!(ann[2]["text"], "a2");
    }

    #[test]
    fn details_cuts_non_ascii_text_and_drops_unsafe_links() {
        let course = json!({ "id": "c1", "name": "Math" });
        let work = vec![json!({
            "id": "w1",
            "title": "Essay",
            "description": "আ".repeat(1_200),
            "dueDate": { "year": 2027, "month": 1, "day": 5 },
            "maxPoints": 20,
            "alternateLink": "http://classroom.google.com/insecure"
        })];
        let subs = vec![json!({
            "courseWorkId": "w1",
            "state": "RETURNED",
            "assignedGrade": 18
        })];
        let anns = vec![json!({
            "text": "é".repeat(1_600),
            "creationTime": "2026-12-30T00:00:00Z",
            "alternateLink": "https://classroom.google.com/a/1"
        })];
        let mats = vec![json!({
            "title": "Slides",
            "description": "é".repeat(1_100),
            "creationTime": "2026-12-29T00:00:00Z",
            "alternateLink": "https://drive.google.com/file/d/x/view"
        })];

        let out = details(&course, &work, &subs, &anns, &mats);
        assert_eq!(
            out["work"][0]["description"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            1_000
        );
        assert_eq!(out["work"][0]["state"], "RETURNED");
        assert_eq!(out["work"][0]["grade"], 18);
        assert!(out["work"][0]["link"].is_null());
        assert_eq!(
            out["announcements"][0]["text"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            1_500
        );
        assert_eq!(
            out["materials"][0]["description"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            1_000
        );
        assert_eq!(
            out["materials"][0]["link"],
            "https://drive.google.com/file/d/x/view"
        );
    }

    #[test]
    fn missing_and_odd_fields_never_panic() {
        let out = summary(
            &json!({ "name": 123 }),
            &[json!({ "dueDate": "nope", "maxPoints": "ten" })],
            &[json!({ "assignedGrade": "A", "late": 1 })],
            &[json!({})],
            now(),
        );
        assert_eq!(out["name"], "(Untitled course)");
        assert_eq!(out["openWork"], json!([]));
        assert_eq!(out["recentlyGraded"], json!([]));
        assert_eq!(out["announcements"][0]["text"], "");

        let det = details(&json!({}), &[json!({})], &[], &[], &[json!({})]);
        assert_eq!(det["work"][0]["title"], "(Untitled)");
        assert_eq!(det["materials"][0]["title"], "(Untitled)");
    }
}
