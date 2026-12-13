//! Google Tasks: wire parsing (task lists, tasks), request bodies and URL
//! building. No I/O here.
//!
//! Google Tasks has two states (`needsAction`, `completed`), a date-only due
//! date, plain-text notes and one level of sub-tasks; no assignee, priority or
//! labels. Ids Astryn shows carry a `gt_` prefix so the webview can route them
//! to this tracker; the Tasks API ids are kept unprefixed in `google_id`.

use serde::Deserialize;
use serde_json::{json, Value};

const API: &str = "https://tasks.googleapis.com/tasks/v1";

/// Prefix of every Astryn id of this tracker (task, list).
pub const ID_PREFIX: &str = "gt_";
/// The two neutral statuses every list has.
pub const TODO_ID: &str = "gt_todo";
pub const DONE_ID: &str = "gt_done";
/// The single viewer: every Google task is the signed-in user's own.
pub const ME: &str = "gt_me";

/// Prefix a Tasks API id.
pub fn app_id(google_id: &str) -> String {
    format!("{ID_PREFIX}{google_id}")
}

/// A date-only `YYYY-MM-DD`, validated as a real calendar day.
pub fn valid_day(s: &str) -> bool {
    s.len() == 10
        && time::Date::parse(s, &time::format_description::well_known::Iso8601::DATE).is_ok()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedList {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTask {
    pub id: String,
    pub parent: Option<String>,
    pub title: String,
    pub notes: Option<String>,
    pub completed: bool,
    pub completed_at: Option<String>,
    /// `YYYY-MM-DD`; Google only stores the date.
    pub due_date: Option<String>,
    /// Google's lexicographic sort key among siblings.
    pub position: String,
    pub web_link: Option<String>,
    pub updated: String,
}

/// What one `tasks.list` item means for the cache.
#[derive(Debug, Clone, PartialEq)]
pub enum TaskChange {
    Upsert(Box<ParsedTask>),
    Delete(String),
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

pub fn parse_lists(items: &[Value]) -> Vec<ParsedList> {
    items
        .iter()
        .filter_map(|l| {
            let id = str_field(l, "id")?;
            let title = str_field(l, "title").unwrap_or_else(|| "Untitled list".to_string());
            Some(ParsedList { id, title })
        })
        .collect()
}

/// An https Google link, so "Open in Google Tasks" can never leave Google.
fn google_link(v: &Value) -> Option<String> {
    str_field(v, "webViewLink").filter(|l| {
        reqwest::Url::parse(l).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str()
                    .is_some_and(|h| h == "google.com" || h.ends_with(".google.com"))
        })
    })
}

/// The date part of Google's `due` timestamp (`2026-12-13T00:00:00.000Z`).
fn due_day(v: &Value) -> Option<String> {
    str_field(v, "due")
        .and_then(|d| d.get(..10).map(str::to_string))
        .filter(|d| valid_day(d))
}

pub fn task_change(v: &Value) -> Option<TaskChange> {
    let id = str_field(v, "id")?;
    if v.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false) {
        return Some(TaskChange::Delete(id));
    }
    let completed = str_field(v, "status").as_deref() == Some("completed");
    Some(TaskChange::Upsert(Box::new(ParsedTask {
        id,
        parent: str_field(v, "parent"),
        title: str_field(v, "title").unwrap_or_default(),
        notes: str_field(v, "notes"),
        completed,
        completed_at: str_field(v, "completed").filter(|_| completed),
        due_date: due_day(v),
        position: str_field(v, "position").unwrap_or_default(),
        web_link: google_link(v),
        updated: str_field(v, "updated").unwrap_or_default(),
    })))
}

/// The neutral status of a task: `(id, name, category, color)`.
pub fn status_of(completed: bool) -> (&'static str, &'static str, &'static str, &'static str) {
    if completed {
        (DONE_ID, "Done", "completed", "#4b9e6a")
    } else {
        (TODO_ID, "To do", "unstarted", "#a3a6b4")
    }
}

/// Whether a neutral status id means "completed" (`None`: not one of ours).
pub fn status_completed(state_id: &str) -> Option<bool> {
    match state_id {
        DONE_ID => Some(true),
        TODO_ID => Some(false),
        _ => None,
    }
}

// ---- Requests --------------------------------------------------------------

fn base(segments: &[&str], query: &[(&str, &str)]) -> String {
    let mut url = reqwest::Url::parse(API).expect("valid");
    url.path_segments_mut().expect("has path").extend(segments);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    url.to_string()
}

pub fn lists_url(page_token: Option<&str>) -> String {
    let mut q = vec![("maxResults", "100")];
    if let Some(t) = page_token {
        q.push(("pageToken", t));
    }
    base(&["users", "@me", "lists"], &q)
}

/// Every task, completed and hidden ones too; with `updated_min`, only what
/// changed since then, including deletions.
pub fn tasks_url(list_id: &str, updated_min: Option<&str>, page_token: Option<&str>) -> String {
    let mut q = vec![
        ("maxResults", "100"),
        ("showCompleted", "true"),
        ("showHidden", "true"),
    ];
    if let Some(m) = updated_min {
        q.push(("showDeleted", "true"));
        q.push(("updatedMin", m));
    }
    if let Some(t) = page_token {
        q.push(("pageToken", t));
    }
    base(&["lists", list_id, "tasks"], &q)
}

pub fn insert_url(list_id: &str, parent: Option<&str>) -> String {
    match parent {
        Some(p) => base(&["lists", list_id, "tasks"], &[("parent", p)]),
        None => base(&["lists", list_id, "tasks"], &[]),
    }
}

pub fn task_url(list_id: &str, task_id: &str) -> String {
    base(&["lists", list_id, "tasks", task_id], &[])
}

// ---- Request bodies --------------------------------------------------------

const MAX_TITLE: usize = 1024;
const MAX_NOTES: usize = 8192;

/// The due timestamp Google expects for a date.
fn due_timestamp(day: &str) -> String {
    format!("{day}T00:00:00.000Z")
}

fn double_option<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(de).map(Some)
}

/// The neutral patch, narrowed to what Google Tasks has. Omitted => unchanged;
/// `null` => cleared. Fields Google Tasks lacks (priority, assignee, labels,
/// estimate, cycle, project, team, parent) are accepted and ignored so one
/// shared optimistic path can send a whole neutral patch.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub state_id: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub due_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BodyError {
    Invalid,
}

fn clean_title(t: &str) -> Result<String, BodyError> {
    let t = t.trim();
    if t.is_empty() || t.chars().count() > MAX_TITLE {
        return Err(BodyError::Invalid);
    }
    Ok(t.to_string())
}

fn clean_notes(n: &str) -> Result<Option<String>, BodyError> {
    if n.chars().count() > MAX_NOTES {
        return Err(BodyError::Invalid);
    }
    Ok(Some(n.to_string()).filter(|n| !n.trim().is_empty()))
}

fn completed_fields(done: bool, out: &mut serde_json::Map<String, Value>) {
    if done {
        out.insert("status".into(), json!("completed"));
    } else {
        out.insert("status".into(), json!("needsAction"));
        // Reopening must also drop the completion time.
        out.insert("completed".into(), Value::Null);
    }
}

/// The `tasks.patch` body for a patch; empty when it changes nothing Google has.
pub fn patch_body(p: &TaskPatch) -> Result<Value, BodyError> {
    let mut out = serde_json::Map::new();
    if let Some(t) = &p.title {
        out.insert("title".into(), json!(clean_title(t)?));
    }
    if let Some(n) = &p.description {
        let notes = match n {
            Some(n) => clean_notes(n)?,
            None => None,
        };
        out.insert("notes".into(), json!(notes));
    }
    if let Some(d) = &p.due_date {
        match d {
            Some(day) if valid_day(day) => {
                out.insert("due".into(), json!(due_timestamp(day)));
            }
            Some(_) => return Err(BodyError::Invalid),
            None => {
                out.insert("due".into(), Value::Null);
            }
        }
    }
    if let Some(s) = &p.state_id {
        completed_fields(status_completed(s).ok_or(BodyError::Invalid)?, &mut out);
    }
    Ok(Value::Object(out))
}

/// The `tasks.insert` body.
pub fn insert_body(
    title: &str,
    notes: Option<&str>,
    due_date: Option<&str>,
    completed: bool,
) -> Result<Value, BodyError> {
    let mut out = serde_json::Map::new();
    out.insert("title".into(), json!(clean_title(title)?));
    if let Some(n) = notes.map(clean_notes).transpose()?.flatten() {
        out.insert("notes".into(), json!(n));
    }
    if let Some(d) = due_date {
        if !valid_day(d) {
            return Err(BodyError::Invalid);
        }
        out.insert("due".into(), json!(due_timestamp(d)));
    }
    if completed {
        completed_fields(true, &mut out);
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lists_and_skips_unnamed_ids() {
        let items = vec![
            json!({"id":"L1","title":"My Tasks"}),
            json!({"title":"no id"}),
            json!({"id":"L2"}),
        ];
        assert_eq!(
            parse_lists(&items),
            vec![
                ParsedList {
                    id: "L1".into(),
                    title: "My Tasks".into()
                },
                ParsedList {
                    id: "L2".into(),
                    title: "Untitled list".into()
                }
            ]
        );
    }

    #[test]
    fn parses_an_open_task_with_a_date_only_due() {
        let t = json!({
            "id":"t1","title":"Pay rent","status":"needsAction","notes":"by the 5th",
            "due":"2026-12-05T00:00:00.000Z","parent":"p0","position":"00000000000000000007",
            "updated":"2026-12-01T10:00:00.000Z",
            "webViewLink":"https://tasks.google.com/task/t1"
        });
        let Some(TaskChange::Upsert(p)) = task_change(&t) else {
            panic!("upsert")
        };
        assert_eq!(p.due_date.as_deref(), Some("2026-12-05"));
        assert_eq!(p.parent.as_deref(), Some("p0"));
        assert_eq!(p.notes.as_deref(), Some("by the 5th"));
        assert!(!p.completed);
        assert_eq!(
            p.web_link.as_deref(),
            Some("https://tasks.google.com/task/t1")
        );
        assert_eq!(status_of(p.completed).2, "unstarted");
    }

    #[test]
    fn a_completed_task_keeps_its_completion_time_and_maps_to_done() {
        let t = json!({"id":"t2","title":"x","status":"completed",
            "completed":"2026-12-02T09:00:00.000Z","updated":"2026-12-02T09:00:00.000Z"});
        let Some(TaskChange::Upsert(p)) = task_change(&t) else {
            panic!("upsert")
        };
        assert!(p.completed);
        assert_eq!(p.completed_at.as_deref(), Some("2026-12-02T09:00:00.000Z"));
        assert_eq!(status_of(p.completed).0, DONE_ID);
        // A stale `completed` stamp on an open task is ignored.
        let open = json!({"id":"t3","status":"needsAction","completed":"2026-01-01T00:00:00Z"});
        let Some(TaskChange::Upsert(o)) = task_change(&open) else {
            panic!("upsert")
        };
        assert_eq!(o.completed_at, None);
    }

    #[test]
    fn deleted_tasks_and_hostile_links_and_bad_dues() {
        assert_eq!(
            task_change(&json!({"id":"t4","deleted":true})),
            Some(TaskChange::Delete("t4".into()))
        );
        assert_eq!(task_change(&json!({"title":"no id"})), None);
        let Some(TaskChange::Upsert(p)) = task_change(&json!({
            "id":"t5","due":"nonsense","webViewLink":"https://evil.example/x"
        })) else {
            panic!("upsert")
        };
        assert_eq!(p.due_date, None);
        assert_eq!(p.web_link, None);
    }

    #[test]
    fn urls_target_the_tasks_api_and_ask_for_everything() {
        let u = tasks_url("L/1", Some("2026-12-01T00:00:00Z"), Some("pg"));
        assert!(u.starts_with("https://tasks.googleapis.com/tasks/v1/lists/L%2F1/tasks?"));
        assert!(u.contains("showCompleted=true") && u.contains("showHidden=true"));
        assert!(
            u.contains("showDeleted=true") && u.contains("updatedMin=2026-12-01T00%3A00%3A00Z")
        );
        assert!(u.contains("pageToken=pg"));
        // A full read has no deletions to learn about.
        assert!(!tasks_url("L", None, None).contains("showDeleted"));
        assert!(crate::google::client::is_google_api_url(&lists_url(None)));
        assert!(insert_url("L", Some("p")).ends_with("/lists/L/tasks?parent=p"));
        assert!(task_url("L", "T").ends_with("/lists/L/tasks/T"));
    }

    #[test]
    fn patch_bodies_map_the_neutral_fields() {
        let p: TaskPatch = serde_json::from_value(json!({
            "title":" Rent ","dueDate":"2026-12-05","description":"notes",
            "priority":2,"assigneeId":"x"
        }))
        .unwrap();
        assert_eq!(
            patch_body(&p).unwrap(),
            json!({"title":"Rent","due":"2026-12-05T00:00:00.000Z","notes":"notes"})
        );
        let clear: TaskPatch =
            serde_json::from_value(json!({"dueDate":null,"description":null})).unwrap();
        assert_eq!(
            patch_body(&clear).unwrap(),
            json!({"due":null,"notes":null})
        );
        let done: TaskPatch = serde_json::from_value(json!({"stateId":"gt_done"})).unwrap();
        assert_eq!(patch_body(&done).unwrap(), json!({"status":"completed"}));
        let reopen: TaskPatch = serde_json::from_value(json!({"stateId":"gt_todo"})).unwrap();
        assert_eq!(
            patch_body(&reopen).unwrap(),
            json!({"status":"needsAction","completed":null})
        );
        // Only Google-shaped fields reach the wire.
        let other: TaskPatch = serde_json::from_value(json!({"priority":1})).unwrap();
        assert_eq!(patch_body(&other).unwrap(), json!({}));
    }

    #[test]
    fn bodies_reject_bad_input() {
        let blank: TaskPatch = serde_json::from_value(json!({"title":"  "})).unwrap();
        assert_eq!(patch_body(&blank), Err(BodyError::Invalid));
        let day: TaskPatch = serde_json::from_value(json!({"dueDate":"2026-02-30"})).unwrap();
        assert_eq!(patch_body(&day), Err(BodyError::Invalid));
        let state: TaskPatch = serde_json::from_value(json!({"stateId":"lt_x"})).unwrap();
        assert_eq!(patch_body(&state), Err(BodyError::Invalid));
        assert_eq!(insert_body("", None, None, false), Err(BodyError::Invalid));
        assert_eq!(
            insert_body("a", None, Some("nope"), false),
            Err(BodyError::Invalid)
        );
        assert_eq!(
            insert_body("a", Some("n"), Some("2026-12-05"), true).unwrap(),
            json!({"title":"a","notes":"n","due":"2026-12-05T00:00:00.000Z","status":"completed"})
        );
    }
}
