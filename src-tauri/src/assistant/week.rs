//! Builds a compact JSON view of one Asia/Dhaka work week (Sunday to Saturday)
//! from the local task and calendar caches.

use serde_json::{json, Map, Value};
use time::format_description::well_known::Iso8601;
use time::{Date, Duration, OffsetDateTime};

use super::{approvals, items, tools};
use crate::commands::AppState;
use crate::db::google as google_db;
use crate::google::calendar;
use crate::modules::ModuleId;

const MIN_OFFSET: i64 = -8;
const MAX_OFFSET: i64 = 8;
const MAX_TITLE_CHARS: usize = 200;
const MAX_OVERDUE: usize = 60;
const MAX_TASKS_PER_DAY: usize = 40;
const MAX_EVENTS_PER_DAY: usize = 30;

/// Inclusive `(sunday, saturday)` bounds of the Dhaka week shifted by `offset` weeks.
pub fn week_bounds(now: OffsetDateTime, offset: i64) -> (Date, Date) {
    let today = now.to_offset(approvals::dhaka_offset()).date();
    let start = today - Duration::days(i64::from(today.weekday().number_days_from_sunday()))
        + Duration::days(offset * 7);
    (start, start + Duration::days(6))
}

fn parse_offset(args: &Value) -> Result<i64, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
    for key in obj.keys() {
        if key != "offset" {
            return Err(tools::INVALID_ARGS.to_string());
        }
    }
    match obj.get("offset") {
        None => Ok(0),
        Some(v) => {
            let n = v.as_i64().ok_or_else(|| tools::INVALID_ARGS.to_string())?;
            if !(MIN_OFFSET..=MAX_OFFSET).contains(&n) {
                return Err(tools::INVALID_ARGS.to_string());
            }
            Ok(n)
        }
    }
}

fn format_hhmm(iso: &str) -> Option<String> {
    let dt = calendar::parse_instant(iso)?.to_offset(approvals::dhaka_offset());
    Some(format!("{:02}:{:02}", dt.hour(), dt.minute()))
}

fn task_json(t: &items::ViewerTask, due: &str) -> Value {
    let status = t.state_name.as_deref().unwrap_or(&t.state_type);
    json!({
        "source": t.source,
        "id": t.id,
        "identifier": t.identifier,
        "title": items::truncate_chars(&t.title, MAX_TITLE_CHARS),
        "due": due,
        "status": status,
        "canReschedule": t.source != "jira",
    })
}

fn event_json(e: &google_db::EventRow) -> Value {
    let title = items::truncate_chars(&e.title, MAX_TITLE_CHARS);
    if e.all_day {
        json!({
            "title": title,
            "allDay": true,
            "calendar": e.calendar_name,
        })
    } else {
        let mut obj = Map::new();
        obj.insert("title".into(), json!(title));
        if let Some(s) = format_hhmm(&e.start_at) {
            obj.insert("start".into(), json!(s));
        }
        if let Some(end) = format_hhmm(&e.end_at) {
            obj.insert("end".into(), json!(end));
        }
        obj.insert("allDay".into(), json!(false));
        obj.insert("calendar".into(), json!(e.calendar_name));
        Value::Object(obj)
    }
}

pub async fn week_json(
    state: &AppState,
    args: &Value,
    now: OffsetDateTime,
) -> Result<String, String> {
    let offset = parse_offset(args)?;
    let today = now.to_offset(approvals::dhaka_offset()).date();
    let today_str = today.to_string();
    let (week_start, week_end) = week_bounds(now, offset);
    let week_start_str = week_start.to_string();
    let week_end_str = week_end.to_string();
    let day_after_end_str = (week_end + Duration::days(1)).to_string();

    let tasks = items::load_viewer_tasks(state).await?;
    let mut overdue: Vec<(String, String, items::ViewerTask)> = Vec::new();
    let mut day_tasks: [Vec<(String, items::ViewerTask)>; 7] = std::array::from_fn(|_| Vec::new());

    for t in tasks {
        if matches!(t.state_type.as_str(), "completed" | "canceled") {
            continue;
        }
        let Some(due) = t.due_date.as_deref().filter(|d| !d.is_empty()) else {
            continue;
        };
        if offset == 0 && due < today_str.as_str() {
            overdue.push((due.to_string(), t.identifier.clone(), t));
            continue;
        }
        if due >= week_start_str.as_str() && due <= week_end_str.as_str() {
            if let Ok(d) = Date::parse(due, &Iso8601::DATE) {
                let idx = (d - week_start).whole_days();
                if (0..7).contains(&idx) {
                    day_tasks[idx as usize].push((t.identifier.clone(), t));
                }
            }
        }
    }

    overdue.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let overdue_more = overdue.len().saturating_sub(MAX_OVERDUE);
    let overdue_out: Vec<Value> = overdue
        .iter()
        .take(MAX_OVERDUE)
        .map(|(due, _, t)| task_json(t, due))
        .collect();

    let mut day_events: [Vec<Value>; 7] = std::array::from_fn(|_| Vec::new());
    if state.module_active(ModuleId::GoogleCalendar) {
        let events = google_db::list_events(&state.pool, &week_start_str, &day_after_end_str)
            .await
            .map_err(|_| "Internal error.".to_string())?;
        for e in &events {
            let (Ok(ev_start), Ok(ev_end)) = (
                Date::parse(&e.start_day, &Iso8601::DATE),
                Date::parse(&e.end_day, &Iso8601::DATE),
            ) else {
                continue;
            };
            let ev_val = event_json(e);
            for (i, slot) in day_events.iter_mut().enumerate() {
                let day = week_start + Duration::days(i as i64);
                if day >= ev_start && day <= ev_end {
                    slot.push(ev_val.clone());
                }
            }
        }
    }

    let mut days = Vec::with_capacity(7);
    for (i, (tasks_slot, events_slot)) in day_tasks.iter_mut().zip(day_events.iter()).enumerate() {
        let day = week_start + Duration::days(i as i64);
        let date_str = day.to_string();

        tasks_slot.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.title.cmp(&b.1.title)));
        let tasks_more = tasks_slot.len().saturating_sub(MAX_TASKS_PER_DAY);
        let tasks_out: Vec<Value> = tasks_slot
            .iter()
            .take(MAX_TASKS_PER_DAY)
            .map(|(_, t)| task_json(t, &date_str))
            .collect();

        let events_more = events_slot.len().saturating_sub(MAX_EVENTS_PER_DAY);
        let events_out: Vec<Value> = events_slot
            .iter()
            .take(MAX_EVENTS_PER_DAY)
            .cloned()
            .collect();

        let mut day_obj = Map::new();
        day_obj.insert("date".into(), json!(date_str));
        day_obj.insert("weekday".into(), json!(day.weekday().to_string()));
        day_obj.insert("tasks".into(), Value::Array(tasks_out));
        day_obj.insert("events".into(), Value::Array(events_out));
        let more = tasks_more + events_more;
        if more > 0 {
            day_obj.insert("more".into(), json!(more));
        }
        days.push(Value::Object(day_obj));
    }

    let mut root = Map::new();
    root.insert("weekStart".into(), json!(week_start_str));
    root.insert("weekEnd".into(), json!(week_end_str));
    root.insert("today".into(), json!(today_str));
    root.insert("overdue".into(), Value::Array(overdue_out));
    if overdue_more > 0 {
        root.insert("overdueMore".into(), json!(overdue_more));
    }
    root.insert("days".into(), Value::Array(days));

    serde_json::to_string(&Value::Object(root)).map_err(|_| "Internal error.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_state;
    use crate::db;
    use crate::db::google::{replace_events, upsert_account, upsert_calendars};
    use crate::db::issues::{upsert_issue, IssueRecord};
    use crate::google::calendar::{ParsedCalendar, ParsedEvent};
    use time::macros::date;

    fn linear_rec(
        id: &str,
        title: &str,
        due: Option<&str>,
        state_type: &str,
        assignee: &str,
    ) -> IssueRecord {
        IssueRecord {
            id: id.into(),
            identifier: format!("ENG-{id}"),
            title: title.into(),
            description: None,
            due_date: due.map(str::to_string),
            started_at: None,
            completed_at: None,
            priority: 2,
            url: "https://linear.app/x".into(),
            state_id: Some("s1".into()),
            state_name: Some(state_type.into()),
            state_type: Some(state_type.into()),
            state_color: Some("#fff".into()),
            assignee_id: Some(assignee.into()),
            assignee_name: Some("User".into()),
            team_id: Some("t1".into()),
            team_key: Some("ENG".into()),
            project_id: None,
            project_name: None,
            parent_id: None,
            estimate: None,
            cycle_name: None,
            cycle_number: None,
            milestone_name: None,
            link_count: 0,
            pr_count: 0,
            attachments_truncated: false,
            created_at: "2026-12-01T00:00:00Z".into(),
            updated_at: "2026-12-20T00:00:00Z".into(),
            archived_at: None,
            raw_json: "{}".into(),
        }
    }

    async fn seed_linear(pool: &sqlx::SqlitePool, r: &IssueRecord) {
        let mut tx = pool.begin().await.unwrap();
        upsert_issue(&mut tx, r).await.unwrap();
        tx.commit().await.unwrap();
    }

    #[test]
    fn week_bounds_handles_sunday_saturday_late_dhaka_and_offset() {
        // Sunday 2026-12-27 00:30 Dhaka = Saturday 2026-12-26T18:30:00Z.
        let sunday = calendar::parse_instant("2026-12-26T18:30:00Z").unwrap();
        assert_eq!(
            week_bounds(sunday, 0),
            (date!(2026 - 12 - 27), date!(2027 - 01 - 02))
        );

        // Saturday 2027-01-02 23:30 Dhaka = Saturday 2027-01-02T17:30:00Z.
        let sat_late = calendar::parse_instant("2027-01-02T17:30:00Z").unwrap();
        assert_eq!(
            week_bounds(sat_late, 0),
            (date!(2026 - 12 - 27), date!(2027 - 01 - 02))
        );
        assert_eq!(
            week_bounds(sat_late, 1),
            (date!(2027 - 01 - 03), date!(2027 - 01 - 09))
        );
    }

    #[tokio::test]
    async fn week_json_filters_tasks_spreads_multiday_events_and_rejects_bad_offsets() {
        let (_d, state) =
            test_state(&[ModuleId::Linear, ModuleId::Jira, ModuleId::GoogleCalendar]).await;
        let pool = &state.pool;
        // Wednesday 2026-12-30 10:00 Dhaka (04:00 UTC); week is 2026-12-27..2027-01-02.
        let now = calendar::parse_instant("2026-12-30T04:00:00Z").unwrap();

        db::save_identity(pool, "u_me", "Me", "org1", "Org", "org")
            .await
            .unwrap();
        // Overdue earlier in this same week: must appear in overdue, not under Tuesday.
        seed_linear(
            pool,
            &linear_rec("1", "Overdue task", Some("2026-12-29"), "started", "u_me"),
        )
        .await;
        seed_linear(
            pool,
            &linear_rec("2", "Due today", Some("2026-12-30"), "unstarted", "u_me"),
        )
        .await;
        seed_linear(
            pool,
            &linear_rec("3", "Next week", Some("2027-01-04"), "unstarted", "u_me"),
        )
        .await;
        seed_linear(
            pool,
            &linear_rec("4", "Completed", Some("2026-12-30"), "completed", "u_me"),
        )
        .await;
        seed_linear(
            pool,
            &linear_rec("5", "Other user", Some("2026-12-30"), "started", "u_other"),
        )
        .await;

        db::jira::save_viewer(pool, "jr_me", "Me").await.unwrap();
        sqlx::query(
            "INSERT INTO jira_issues (id, identifier, title, url, state_name, state_type, assignee_id, due_date, created_at, updated_at)
             VALUES ('jr_1','PROJ-1','Jira item','u','Doing','started','jr_me','2026-12-31','t','t')",
        )
        .execute(pool)
        .await
        .unwrap();

        upsert_account(pool, "a1", Some("me@example.com"), &[], "t")
            .await
            .unwrap();
        upsert_calendars(
            pool,
            "a1",
            &[ParsedCalendar {
                id: "c1".into(),
                name: "Work".into(),
                color: None,
                primary: true,
                access_role: None,
            }],
        )
        .await
        .unwrap();
        replace_events(
            pool,
            "a1",
            "c1",
            &[
                ParsedEvent {
                    id: "ev_multi".into(),
                    title: "Offsite".into(),
                    description: None,
                    location: None,
                    html_link: None,
                    meet_link: None,
                    all_day: true,
                    start_at: "2026-12-29".into(),
                    end_at: "2027-01-01".into(),
                    start_day: "2026-12-29".into(),
                    end_day: "2026-12-31".into(),
                    attendee_count: 0,
                },
                ParsedEvent {
                    id: "ev_timed".into(),
                    title: "Sync".into(),
                    description: None,
                    location: None,
                    html_link: None,
                    meet_link: None,
                    all_day: false,
                    start_at: "2026-12-30T04:30:00Z".into(),
                    end_at: "2026-12-30T05:00:00Z".into(),
                    start_day: "2026-12-30".into(),
                    end_day: "2026-12-30".into(),
                    attendee_count: 0,
                },
            ],
            None,
            "t",
        )
        .await
        .unwrap();

        // Bad offsets / args rejected with INVALID_ARGS.
        for bad in [
            json!({ "offset": -9 }),
            json!({ "offset": 9 }),
            json!({ "offset": 1.0 }),
            json!({ "offset": "1" }),
            json!({ "offset": null }),
            json!({ "extra": 0 }),
        ] {
            assert_eq!(
                week_json(&state, &bad, now).await.unwrap_err(),
                tools::INVALID_ARGS,
                "{bad}"
            );
        }

        // Offset 0.
        let v: Value =
            serde_json::from_str(&week_json(&state, &json!({}), now).await.unwrap()).unwrap();
        assert_eq!(v["weekStart"], json!("2026-12-27"));
        assert_eq!(v["weekEnd"], json!("2027-01-02"));
        assert_eq!(v["today"], json!("2026-12-30"));
        assert!(v.get("overdueMore").is_none());

        let overdue = v["overdue"].as_array().unwrap();
        assert_eq!(overdue.len(), 1);
        assert_eq!(overdue[0]["identifier"], json!("ENG-1"));
        assert_eq!(overdue[0]["canReschedule"], json!(true));

        let days = v["days"].as_array().unwrap();
        assert_eq!(days.len(), 7);
        // Tuesday 2026-12-29: overdue task must NOT repeat here; offsite event is here.
        assert!(days[2]["tasks"].as_array().unwrap().is_empty());
        assert_eq!(days[2]["events"].as_array().unwrap().len(), 1);
        assert_eq!(days[2]["events"][0]["title"], json!("Offsite"));
        assert!(days[2]["events"][0].get("start").is_none());
        assert!(days[2]["events"][0].get("end").is_none());
        assert_eq!(days[2]["events"][0]["allDay"], json!(true));
        // Wednesday 2026-12-30: only due-today open viewer task; offsite + timed sync.
        let wed_tasks = days[3]["tasks"].as_array().unwrap();
        assert_eq!(wed_tasks.len(), 1);
        assert_eq!(wed_tasks[0]["identifier"], json!("ENG-2"));
        let wed_events = days[3]["events"].as_array().unwrap();
        assert_eq!(wed_events.len(), 2);
        assert_eq!(wed_events[1]["title"], json!("Sync"));
        assert_eq!(wed_events[1]["start"], json!("10:30"));
        assert_eq!(wed_events[1]["end"], json!("11:00"));
        assert_eq!(wed_events[1]["allDay"], json!(false));
        assert_eq!(wed_events[1]["calendar"], json!("Work"));
        // Thursday 2026-12-31: Jira task (read-only) + last day of offsite.
        let thu_tasks = days[4]["tasks"].as_array().unwrap();
        assert_eq!(thu_tasks.len(), 1);
        assert_eq!(thu_tasks[0]["identifier"], json!("PROJ-1"));
        assert_eq!(thu_tasks[0]["canReschedule"], json!(false));
        assert_eq!(days[4]["events"].as_array().unwrap().len(), 1);
        // Friday 2027-01-01: offsite ended on 2026-12-31 (inclusive), so no event.
        assert!(days[5]["events"].as_array().unwrap().is_empty());

        // Offset +1: overdue omitted (empty), next-week task appears on Monday 2027-01-04.
        let next: Value = serde_json::from_str(
            &week_json(&state, &json!({ "offset": 1 }), now)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(next["weekStart"], json!("2027-01-03"));
        assert_eq!(next["weekEnd"], json!("2027-01-09"));
        assert!(next["overdue"].as_array().unwrap().is_empty());
        let mon_tasks = next["days"][1]["tasks"].as_array().unwrap();
        assert_eq!(mon_tasks.len(), 1);
        assert_eq!(mon_tasks[0]["identifier"], json!("ENG-3"));
    }
}
