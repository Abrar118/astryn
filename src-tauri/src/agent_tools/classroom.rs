//! Live, read-only Google Classroom tools for the local assistant. Nothing is
//! cached in SQLite; errors stay sanitized and one failing account never hides
//! the others.

use std::future::Future;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use time::OffsetDateTime;

use super::tools::{parse, R};
use crate::commands::google::map_google_err;
use crate::commands::AppState;
use crate::db::google::{self as google_db, AccountSummary};
use crate::google::classroom;
use crate::google::client::{paginate, Paged};
use crate::google::{valid_account_id, GoogleError};
use crate::modules::ModuleId;

const MAX_COURSE_PAGES: usize = 2;
const MAX_SUBMISSION_PAGES: usize = 3;
const MAX_COURSES: usize = 20;
const FORBIDDEN_MSG: &str = "Google refused access. Turn on the Classroom API in Google Cloud, then reconnect this account in Settings, Google.";
const NO_ACCOUNT_MSG: &str =
    "No Google account is connected for Classroom. Add one in Settings, Google.";

fn classroom_err(e: GoogleError) -> String {
    match e {
        GoogleError::Forbidden => FORBIDDEN_MSG.to_string(),
        other => map_google_err(other).to_string(),
    }
}

fn part_unavailable(e: &GoogleError) -> bool {
    matches!(e, GoogleError::Forbidden | GoogleError::NotFound)
}

fn take_part(
    res: Result<Value, GoogleError>,
    key: &str,
    name: &'static str,
    unavailable: &mut Vec<&'static str>,
) -> Result<Vec<Value>, GoogleError> {
    match res {
        Ok(v) => Ok(v
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()),
        Err(e) if part_unavailable(&e) => {
            unavailable.push(name);
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

fn take_subs(
    res: Result<Paged, GoogleError>,
    unavailable: &mut Vec<&'static str>,
) -> Result<Vec<Value>, GoogleError> {
    match res {
        Ok(p) => Ok(p.items),
        Err(e) if part_unavailable(&e) => {
            unavailable.push("submissions");
            Ok(Vec::new())
        }
        Err(e) => Err(e),
    }
}

/// Read one account's active courses (bounded to 2 pages / 20 courses).
/// `Forbidden` or `NotFound` on a course part keeps the course and records the
/// part name under `"unavailable"`; any other error fails the account.
pub async fn list_account_courses<F, Fut>(
    fetch: F,
    now: OffsetDateTime,
) -> Result<(Vec<Value>, bool), GoogleError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    let paged = paginate("courses", MAX_COURSE_PAGES, |t| {
        fetch(classroom::courses_url(t.as_deref()))
    })
    .await?;
    let valid_courses: Vec<Value> = paged
        .items
        .into_iter()
        .filter(|c| {
            c.get("id")
                .and_then(Value::as_str)
                .is_some_and(classroom::is_course_id)
        })
        .collect();
    let more_courses = paged.truncated || valid_courses.len() > MAX_COURSES;
    let mut out = Vec::new();
    for course in valid_courses.into_iter().take(MAX_COURSES) {
        let course_id = course
            .get("id")
            .and_then(Value::as_str)
            .expect("filtered valid");
        let (work_res, subs_res, ann_res) = tokio::join!(
            fetch(classroom::work_url(course_id)),
            paginate("studentSubmissions", MAX_SUBMISSION_PAGES, |t| {
                fetch(classroom::submissions_url(course_id, t.as_deref()))
            }),
            fetch(classroom::announcements_url(course_id, 10)),
        );
        let mut unavailable = Vec::new();
        let work = take_part(work_res, "courseWork", "work", &mut unavailable)?;
        let subs = take_subs(subs_res, &mut unavailable)?;
        let anns = take_part(ann_res, "announcements", "announcements", &mut unavailable)?;
        let mut entry = classroom::summary(&course, &work, &subs, &anns, now);
        if !unavailable.is_empty() {
            if let Some(obj) = entry.as_object_mut() {
                obj.insert("unavailable".into(), json!(unavailable));
            }
        }
        out.push(entry);
    }
    Ok((out, more_courses))
}

async fn list_all_accounts<F, Fut>(accounts: &[AccountSummary], now: OffsetDateTime, fetch: F) -> R
where
    F: Fn(String, String) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    if accounts.is_empty() {
        return Err(NO_ACCOUNT_MSG.to_string());
    }
    let mut out = Vec::with_capacity(accounts.len());
    for acct in accounts {
        let aid = acct.id.as_str();
        let entry = match list_account_courses(|url| fetch(aid.to_string(), url), now).await {
            Ok((courses, more)) => {
                let mut obj = Map::new();
                obj.insert("accountId".into(), json!(acct.id));
                obj.insert("email".into(), json!(acct.email));
                obj.insert("courses".into(), json!(courses));
                if more {
                    obj.insert("moreCourses".into(), json!(true));
                }
                Value::Object(obj)
            }
            Err(e) => json!({
                "accountId": acct.id,
                "email": acct.email,
                "error": classroom_err(e),
            }),
        };
        out.push(entry);
    }
    Ok(json!({ "accounts": out }))
}

/// Fetch one course's metadata, work, submissions, announcements and materials.
pub async fn fetch_course_detail<F, Fut>(course_id: &str, fetch: F) -> Result<Value, GoogleError>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Result<Value, GoogleError>>,
{
    let (course_res, work_res, subs_res, ann_res, mat_res) = tokio::join!(
        fetch(classroom::course_url(course_id)),
        fetch(classroom::work_url(course_id)),
        paginate("studentSubmissions", MAX_SUBMISSION_PAGES, |t| {
            fetch(classroom::submissions_url(course_id, t.as_deref()))
        }),
        fetch(classroom::announcements_url(course_id, 10)),
        fetch(classroom::materials_url(course_id, 10)),
    );
    let course = course_res?;
    let mut unavailable = Vec::new();
    let work = take_part(work_res, "courseWork", "work", &mut unavailable)?;
    let subs = take_subs(subs_res, &mut unavailable)?;
    let anns = take_part(ann_res, "announcements", "announcements", &mut unavailable)?;
    let mats = take_part(mat_res, "courseWorkMaterial", "materials", &mut unavailable)?;
    let mut out = classroom::details(&course, &work, &subs, &anns, &mats);
    if !unavailable.is_empty() {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("unavailable".into(), json!(unavailable));
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CourseArgs {
    account_id: String,
    course_id: String,
}

pub(super) fn check_course_args(args: Value) -> Result<(), String> {
    parse::<CourseArgs>(args).map(|_| ())
}

pub async fn list_classroom(state: &AppState) -> R {
    let assigned = google_db::accounts_for_service(&state.pool, ModuleId::GoogleClassroom)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    let now = OffsetDateTime::now_utc();
    list_all_accounts(&assigned, now, |account_id, url| {
        let h = state.google.account(&account_id);
        async move { h.get_json(&url).await }
    })
    .await
}

pub async fn get_classroom_course(state: &AppState, args: Value) -> R {
    let a = parse::<CourseArgs>(args)?;
    if !valid_account_id(&a.account_id) {
        return Err("Invalid account id.".to_string());
    }
    if !classroom::is_course_id(&a.course_id) {
        return Err("Invalid course id.".to_string());
    }
    let assigned = google_db::accounts_for_service(&state.pool, ModuleId::GoogleClassroom)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    if !assigned.iter().any(|acc| acc.id == a.account_id) {
        return Err(NO_ACCOUNT_MSG.to_string());
    }
    let handle = state.google.account(&a.account_id);
    fetch_course_detail(&a.course_id, |url| {
        let h = handle.clone();
        async move { h.get_json(&url).await }
    })
    .await
    .map_err(classroom_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> OffsetDateTime {
        crate::google::calendar::parse_instant("2027-01-01T00:00:00Z").unwrap()
    }

    fn acct(id: &str, email: &str) -> AccountSummary {
        AccountSummary {
            id: id.into(),
            email: Some(email.into()),
        }
    }

    #[tokio::test]
    async fn partly_forbidden_course_keeps_the_course_and_marks_unavailable() {
        let (courses, more) = list_account_courses(
            |url| async move {
                if url.contains("/courses?") {
                    Ok(json!({ "courses": [{ "id": "c1", "name": "Physics" }] }))
                } else if url.contains("/courseWork?") {
                    Err(GoogleError::Forbidden)
                } else if url.contains("/announcements?") {
                    Err(GoogleError::NotFound)
                } else {
                    Ok(json!({ "studentSubmissions": [] }))
                }
            },
            now(),
        )
        .await
        .unwrap();
        assert!(!more);
        assert_eq!(courses.len(), 1);
        assert_eq!(courses[0]["courseId"], "c1");
        assert_eq!(courses[0]["unavailable"], json!(["work", "announcements"]));
    }

    #[tokio::test]
    async fn failing_account_does_not_hide_working_account() {
        let accounts = vec![
            acct("a1", "refused@corp.example"),
            acct("a2", "ok@corp.example"),
        ];
        let out = list_all_accounts(&accounts, now(), |aid, url| async move {
            if aid == "a1" {
                Err(GoogleError::Forbidden)
            } else if url.contains("/courses?") {
                Ok(json!({ "courses": [{ "id": "c1", "name": "History" }] }))
            } else {
                Ok(json!({}))
            }
        })
        .await
        .unwrap();
        let list = out["accounts"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["accountId"], "a1");
        assert_eq!(list[0]["error"], FORBIDDEN_MSG);
        assert!(list[0].get("courses").is_none());
        assert_eq!(list[1]["accountId"], "a2");
        assert_eq!(list[1]["courses"][0]["name"], "History");
        assert!(list[1].get("moreCourses").is_none());
    }

    #[tokio::test]
    async fn course_limit_caps_at_twenty_and_sets_more_courses() {
        let many: Vec<Value> = (0..21)
            .map(|i| json!({ "id": format!("c{i}"), "name": format!("Course {i}") }))
            .collect();
        let out = list_all_accounts(&[acct("a1", "me@corp.example")], now(), move |_, url| {
            let many = many.clone();
            async move {
                if url.contains("/courses?") {
                    Ok(json!({ "courses": many }))
                } else {
                    Ok(json!({}))
                }
            }
        })
        .await
        .unwrap();
        let first = &out["accounts"][0];
        assert_eq!(first["courses"].as_array().unwrap().len(), 20);
        assert_eq!(first["moreCourses"], true);

        // No accounts returns the expected error.
        assert_eq!(
            list_all_accounts(&[], now(), |_, _| async { Ok(json!({})) })
                .await
                .unwrap_err(),
            NO_ACCOUNT_MSG
        );
    }

    #[tokio::test]
    async fn detail_marks_unavailable_parts_and_keeps_course() {
        let out = fetch_course_detail("c1", |url| async move {
            if url == classroom::course_url("c1") {
                Ok(json!({ "id": "c1", "name": "Bio" }))
            } else if url.contains("/courseWorkMaterials?") {
                Err(GoogleError::Forbidden)
            } else {
                Ok(json!({}))
            }
        })
        .await
        .unwrap();
        assert_eq!(out["courseId"], "c1");
        assert_eq!(out["name"], "Bio");
        assert_eq!(out["unavailable"], json!(["materials"]));
    }
}
