//! Creating a Jira ticket: what a space needs, the approved ticket, and where
//! it landed on the board.

use std::collections::BTreeMap;
use std::future::Future;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::{adf, JiraError, JiraRequest};

pub const MAY_HAVE_BEEN_CREATED_MSG: &str = "The ticket may have been created. Check Jira.";
pub const MAY_HAVE_MOVED_MSG: &str = "The ticket may have moved. Check the board.";
const MAX_SUMMARY: usize = 255;
const MAX_DESCRIPTION: usize = 10_000;
const MAX_ALLOWED_SHOWN: usize = 30;
/// Filled by Astryn or by Jira itself.
const OWN_FIELDS: [&str; 5] = ["project", "issuetype", "summary", "description", "reporter"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Named {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub id: String,
    pub name: String,
    pub required: bool,
    pub has_default: bool,
    pub kind: String,
    pub items: String,
    pub allowed: Vec<Named>,
}

pub fn valid_project_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 32
        && key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn text_of(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::to_string)
        .or_else(|| v.as_i64().map(|n| n.to_string()))
}

fn named(v: &Value) -> Option<Named> {
    Some(Named {
        id: text_of(&v["id"])?,
        name: text_of(&v["name"]).or_else(|| text_of(&v["value"]))?,
    })
}

/// The list under `key`, or under `values` as paged Jira answers name it.
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, JiraError> {
    v[key]
        .as_array()
        .or_else(|| v["values"].as_array())
        .ok_or(JiraError::Malformed)
}

/// `/rest/api/3/issue/createmeta/{project}/issuetypes`. Sub-tasks need a
/// parent, which this tool does not set.
pub fn parse_issue_types(v: &Value) -> Result<Vec<Named>, JiraError> {
    Ok(list(v, "issueTypes")?
        .iter()
        .filter(|t| t["subtask"] != true)
        .filter_map(named)
        .collect())
}

/// `/rest/api/3/issue/createmeta/{project}/issuetypes/{type}`.
pub fn parse_fields(v: &Value) -> Result<Vec<Field>, JiraError> {
    Ok(list(v, "fields")?
        .iter()
        .filter_map(|f| {
            Some(Field {
                id: text_of(&f["fieldId"]).or_else(|| text_of(&f["key"]))?,
                name: text_of(&f["name"])?,
                required: f["required"] == true,
                has_default: f["hasDefaultValue"] == true,
                kind: text_of(&f["schema"]["type"]).unwrap_or_default(),
                items: text_of(&f["schema"]["items"]).unwrap_or_default(),
                allowed: f["allowedValues"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(named)
                    .collect(),
            })
        })
        .collect())
}

/// `/rest/agile/1.0/board?projectKeyOrId=…`.
pub fn parse_boards(v: &Value) -> Result<Vec<Named>, JiraError> {
    Ok(list(v, "values")?.iter().filter_map(named).collect())
}

fn choices(field: &Field) -> String {
    field
        .allowed
        .iter()
        .take(MAX_ALLOWED_SHOWN)
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The fields the owner must give, as text for the model.
pub fn required_text(field: &Field) -> String {
    if field.allowed.is_empty() {
        field.name.clone()
    } else {
        format!("{} (one of: {})", field.name, choices(field))
    }
}

pub fn is_needed(field: &Field) -> bool {
    field.required && !field.has_default && !OWN_FIELDS.contains(&field.id.as_str())
}

fn pick(field: &Field, given: &str) -> Result<Named, String> {
    field
        .allowed
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(given.trim()) || a.id == given.trim())
        .cloned()
        .ok_or_else(|| format!("{} must be one of: {}.", field.name, choices(field)))
}

/// One given value as Jira wants it, and as the card shows it.
fn convert(field: &Field, given: &Value) -> Result<(Value, String), String> {
    let unsupported = || {
        format!(
            "Astryn can't fill the field \"{}\". Create this ticket in Jira.",
            field.name
        )
    };
    let many = || -> Result<Vec<String>, String> {
        match given {
            Value::Array(items) => items
                .iter()
                .map(|v| text_of(v).ok_or_else(unsupported))
                .collect(),
            other => Ok(vec![text_of(other).ok_or_else(unsupported)?]),
        }
    };
    if field.kind == "array" {
        if !field.allowed.is_empty() {
            let picked: Vec<Named> = many()?
                .iter()
                .map(|v| pick(field, v))
                .collect::<Result<_, _>>()?;
            let shown: Vec<&str> = picked.iter().map(|p| p.name.as_str()).collect();
            let ids: Vec<Value> = picked.iter().map(|p| json!({ "id": p.id })).collect();
            return Ok((Value::Array(ids), shown.join(", ")));
        }
        if field.items == "string" {
            let values = many()?;
            return Ok((json!(values), values.join(", ")));
        }
        return Err(unsupported());
    }
    if !field.allowed.is_empty() {
        let picked = pick(field, &text_of(given).ok_or_else(unsupported)?)?;
        return Ok((json!({ "id": picked.id }), picked.name));
    }
    match field.kind.as_str() {
        "string" => {
            let text = given.as_str().ok_or_else(unsupported)?;
            Ok((json!(text), text.to_string()))
        }
        "number" => {
            let number = given
                .as_f64()
                .or_else(|| given.as_str().and_then(|s| s.trim().parse().ok()))
                .ok_or_else(|| format!("{} must be a number.", field.name))?;
            Ok((json!(number), number.to_string()))
        }
        "date" => {
            let text = given.as_str().ok_or_else(unsupported)?;
            let ok = text.len() == 10
                && time::Date::parse(text, &time::format_description::well_known::Iso8601::DATE)
                    .is_ok();
            if !ok {
                return Err(format!("{} must be a YYYY-MM-DD date.", field.name));
            }
            Ok((json!(text), text.to_string()))
        }
        _ => Err(unsupported()),
    }
}

/// Extra fields as Jira takes them, and the same by name for the card.
pub type Extra = (Map<String, Value>, BTreeMap<String, String>);

/// The extra fields to send, refusing to guess any the space requires.
pub fn build_fields(
    fields: &[Field],
    given: &Map<String, Value>,
    has_description: bool,
) -> Result<Extra, String> {
    let mut api = Map::new();
    let mut shown = BTreeMap::new();
    for (key, value) in given {
        let field = fields
            .iter()
            .find(|f| f.id == *key || f.name.eq_ignore_ascii_case(key))
            .filter(|f| !OWN_FIELDS.contains(&f.id.as_str()))
            .ok_or_else(|| format!("This ticket type has no field \"{key}\"."))?;
        let (value, text) = convert(field, value)?;
        api.insert(field.id.clone(), value);
        shown.insert(field.name.clone(), text);
    }
    let mut missing: Vec<String> = fields
        .iter()
        .filter(|f| is_needed(f) && !api.contains_key(&f.id))
        .map(required_text)
        .collect();
    let description_needed = fields
        .iter()
        .any(|f| f.id == "description" && f.required && !f.has_default);
    if description_needed && !has_description {
        missing.push("Description".to_string());
    }
    if !missing.is_empty() {
        return Err(format!(
            "Jira needs more before it can create this. Ask the owner for: {}.",
            missing.join("; ")
        ));
    }
    Ok((api, shown))
}

/// What the card shows, and exactly what an approval creates.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ticket {
    pub project: String,
    pub issue_type_id: String,
    pub issue_type: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Extra fields as Jira takes them.
    #[serde(default)]
    pub fields: Map<String, Value>,
    /// The same fields by name, for the card.
    #[serde(default)]
    pub details: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_id: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub board: String,
}

impl Ticket {
    pub fn check(&self) -> Result<(), String> {
        let length = self.summary.chars().count();
        if !valid_project_key(&self.project)
            || self.issue_type_id.is_empty()
            || !self.issue_type_id.chars().all(|c| c.is_ascii_digit())
        {
            return Err("Invalid arguments.".to_string());
        }
        if self.summary.trim().is_empty() || length > MAX_SUMMARY {
            return Err(format!("The title must be 1 to {MAX_SUMMARY} characters."));
        }
        if self.description.chars().count() > MAX_DESCRIPTION {
            return Err("The description is too long.".to_string());
        }
        if self.fields.keys().any(|k| OWN_FIELDS.contains(&k.as_str())) {
            return Err("Invalid arguments.".to_string());
        }
        Ok(())
    }

    pub fn summary_line(&self) -> String {
        format!(
            "Create {} in {}: {}",
            self.issue_type, self.project, self.summary
        )
    }

    fn body(&self) -> Value {
        let mut fields = self.fields.clone();
        fields.insert("project".into(), json!({ "key": self.project }));
        fields.insert("issuetype".into(), json!({ "id": self.issue_type_id }));
        fields.insert("summary".into(), json!(self.summary.trim()));
        if !self.description.trim().is_empty() {
            fields.insert(
                "description".into(),
                adf::plain_text_to_adf(&self.description),
            );
        }
        json!({ "fields": fields })
    }
}

/// The key of a new ticket, and whether it is waiting in the board's backlog.
#[derive(Debug, PartialEq)]
pub struct Created {
    pub key: String,
    pub in_backlog: bool,
    pub message: String,
}

async fn holds<F, Fut>(send: &F, board: i64, list: &str, key: &str) -> Result<bool, JiraError>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    let found = send(JiraRequest::get(format!(
        "/rest/software/1.0/board/{board}/{list}?jql=key%3D{key}&maxResults=1&fields=summary"
    )))
    .await?;
    Ok(found["issues"]
        .as_array()
        .ok_or(JiraError::Malformed)?
        .iter()
        .any(|i| i["key"] == key))
}

/// Creates the ticket once, then looks where it landed.
pub async fn create<F, Fut>(ticket: &Ticket, send: F) -> Result<Created, String>
where
    F: Fn(JiraRequest) -> Fut,
    Fut: Future<Output = Result<Value, JiraError>>,
{
    ticket.check()?;
    let reply = send(JiraRequest::post("/rest/api/3/issue", ticket.body()))
        .await
        .map_err(|e| match e {
            JiraError::Network | JiraError::Server | JiraError::Malformed => {
                MAY_HAVE_BEEN_CREATED_MSG.to_string()
            }
            JiraError::Forbidden => "Jira refused: you can't create tickets there.".to_string(),
            JiraError::BadRequest => {
                "Jira refused the ticket's fields. Nothing was created.".to_string()
            }
            e => e.to_string(),
        })?;
    let key = reply["key"]
        .as_str()
        .filter(|k| {
            !k.is_empty()
                && k.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .ok_or_else(|| MAY_HAVE_BEEN_CREATED_MSG.to_string())?
        .to_string();

    let mut created = Created {
        message: format!("Created {key}."),
        in_backlog: false,
        key,
    };
    let Some(board) = ticket.board_id else {
        return Ok(created);
    };
    let (key, name) = (created.key.clone(), &ticket.board);
    let place = match holds(&send, board, "backlog", &key).await {
        Ok(true) => {
            created.in_backlog = true;
            format!("It is in the backlog of {name}.")
        }
        // A board without a backlog refuses that question; ask the board itself.
        first => match holds(&send, board, "issue", &key).await {
            Ok(true) => format!("It is on the board {name}."),
            Ok(false) if first.is_ok() => {
                format!("It does not show on {name}; that board's filter may leave it out.")
            }
            _ => format!("Couldn't check where it is on {name}."),
        },
    };
    created.message = format!("{} {place}", created.message);
    Ok(created)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Move {
    pub key: String,
    pub board_id: i64,
    pub board: String,
}

impl Move {
    pub fn check(&self) -> Result<(), String> {
        let ok = self
            .key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if self.key.is_empty() || !ok || self.board_id <= 0 {
            return Err("Invalid arguments.".to_string());
        }
        Ok(())
    }

    pub fn summary_line(&self) -> String {
        format!(
            "Move {} from the backlog onto the board {}",
            self.key, self.board
        )
    }

    pub async fn run<F, Fut>(&self, send: F) -> Result<String, String>
    where
        F: FnOnce(JiraRequest) -> Fut,
        Fut: Future<Output = Result<Value, JiraError>>,
    {
        self.check()?;
        send(JiraRequest::post(
            format!("/rest/agile/1.0/board/{}/issue", self.board_id),
            json!({ "issues": [self.key] }),
        ))
        .await
        .map_err(|e| match e {
            JiraError::Network | JiraError::Server | JiraError::Malformed => {
                MAY_HAVE_MOVED_MSG.to_string()
            }
            JiraError::Forbidden => "Jira refused: you can't move tickets there.".to_string(),
            e => e.to_string(),
        })?;
        Ok(format!("Moved {} onto {}.", self.key, self.board))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn fields() -> Vec<Field> {
        parse_fields(&json!({ "fields": [
            { "fieldId": "summary", "name": "Summary", "required": true, "schema": { "type": "string" } },
            { "fieldId": "reporter", "name": "Reporter", "required": true, "schema": { "type": "user" } },
            { "fieldId": "priority", "name": "Priority", "required": true, "schema": { "type": "priority" },
              "allowedValues": [{ "id": "1", "name": "High" }, { "id": "3", "name": "Low" }] },
            { "fieldId": "labels", "name": "Labels", "schema": { "type": "array", "items": "string" } },
            { "fieldId": "assignee", "name": "Assignee", "schema": { "type": "user" } }
        ] }))
        .unwrap()
    }

    fn ticket() -> Ticket {
        Ticket {
            project: "APP".into(),
            issue_type_id: "10001".into(),
            issue_type: "Task".into(),
            summary: "Fix login".into(),
            description: "Steps".into(),
            fields: Map::new(),
            details: BTreeMap::new(),
            board_id: Some(7),
            board: "App board".into(),
        }
    }

    #[test]
    fn a_missing_required_field_is_asked_for_and_never_guessed() {
        let err = build_fields(&fields(), &Map::new(), false).unwrap_err();
        assert!(err.ends_with("Ask the owner for: Priority (one of: High, Low)."));

        let given = json!({ "priority": "high", "Labels": ["a"] });
        let (api, shown) = build_fields(&fields(), given.as_object().unwrap(), false).unwrap();
        assert_eq!(api["priority"], json!({ "id": "1" }));
        assert_eq!(api["labels"], json!(["a"]));
        assert_eq!(shown["Priority"], "High");

        for bad in [
            json!({ "priority": "urgent" }),
            json!({ "priority": "High", "assignee": "bob" }),
            json!({ "priority": "High", "nope": "x" }),
        ] {
            assert!(build_fields(&fields(), bad.as_object().unwrap(), false).is_err());
        }
    }

    type Sent = Mutex<Vec<String>>;

    fn jira<'a>(
        sent: &'a Sent,
        answer: impl Fn(&str) -> Result<Value, JiraError> + 'a,
    ) -> impl Fn(JiraRequest) -> std::future::Ready<Result<Value, JiraError>> + 'a {
        move |req| {
            sent.lock().unwrap().push(req.path.clone());
            std::future::ready(answer(&req.path))
        }
    }

    #[tokio::test]
    async fn a_backlog_landing_is_noticed() {
        let sent = Sent::default();
        let created = create(
            &ticket(),
            jira(&sent, |path| {
                Ok(if path == "/rest/api/3/issue" {
                    json!({ "key": "APP-9" })
                } else {
                    json!({ "issues": [{ "key": "APP-9" }] })
                })
            }),
        )
        .await
        .unwrap();
        assert!(created.in_backlog);
        assert_eq!(
            created.message,
            "Created APP-9. It is in the backlog of App board."
        );
        assert!(sent.lock().unwrap()[1].starts_with("/rest/software/1.0/board/7/backlog?"));
    }

    #[tokio::test]
    async fn without_board_permission_the_ticket_is_still_reported() {
        let sent = Sent::default();
        let created = create(
            &ticket(),
            jira(&sent, |path| {
                if path == "/rest/api/3/issue" {
                    Ok(json!({ "key": "APP-9" }))
                } else {
                    Err(JiraError::Forbidden)
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            created.message,
            "Created APP-9. Couldn't check where it is on App board."
        );
    }

    #[tokio::test]
    async fn an_unclear_create_is_not_retried() {
        let sent = Sent::default();
        let err = create(&ticket(), jira(&sent, |_| Err(JiraError::Network)))
            .await
            .unwrap_err();
        assert_eq!(err, MAY_HAVE_BEEN_CREATED_MSG);
        assert_eq!(sent.lock().unwrap().len(), 1);
    }
}
