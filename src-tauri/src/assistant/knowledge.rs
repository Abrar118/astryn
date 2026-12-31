//! Owner-chosen data folder holding assistant Markdown knowledge pages
//! (Open Knowledge Format: YAML frontmatter + body) and page backups.
//! `Knowledge` is registered as a normal local docs source so the existing
//! docs index and search are reused.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;
use time::{OffsetDateTime, UtcOffset};

use super::{projects, tools};
use crate::commands::CmdError;
use crate::db::docs::{self as ddb, DocsSource};
use crate::doc_search::index::{index_source, IndexStats};
use crate::local_docs;

pub const DATA_DIR_KEY: &str = "assistant_data_dir";
pub const MAX_PAGE_CHARS: usize = 20_000;

pub(crate) const UNAVAILABLE_MSG: &str =
    "The knowledge folder isn't available. Check that its drive is connected.";
pub(crate) const NOT_SET_MSG: &str = "No data folder is set. Choose one in Settings.";

const NOT_ABS_MSG: &str = "Data folder path must be an absolute path.";
const MISSING_DIR_MSG: &str = "That folder doesn't exist or can't be read.";
const NOT_DIR_MSG: &str = "Data path must be a folder.";
const ROOT_MSG: &str = "Choose a folder, not a whole drive.";
const HOME_MSG: &str = "Your home folder can't be used as the data folder.";
pub(crate) const LINK_MSG: &str = "Data folder can't be a symlink or junction.";
const INVALID_PATH_MSG: &str = "Data folder path isn't valid UTF-8.";
const SUBDIR_MSG: &str = "Couldn't create the Knowledge or Backups folder.";
const UNREADABLE_PAGE_MSG: &str = "That page can't be read.";
const PAGE_TOO_LONG_MSG: &str = "That page is too long to change here. Edit the file yourself.";
const TITLE_REQUIRED_MSG: &str = "A new page needs a title.";
pub(crate) const NOTHING_CHANGED_MSG: &str = "Nothing would change.";
pub(crate) const PAGE_CHANGED_MSG: &str = "The page changed. Ask again.";
const BACKUP_FAILED_MSG: &str = "Couldn't keep a copy of the old page, so nothing was changed.";
const SUBDIR_LINK_MSG: &str = "Knowledge folder contains a symlink or junction.";
const WRITE_FAILED_MSG: &str = "Couldn't save that page.";
pub(crate) const INTERNAL_MSG: &str = "Internal error.";
const BAD_PATH_MSG: &str = "Invalid knowledge page path.";

const SOURCE_NAME: &str = "Assistant knowledge";
const MAX_PATH_CHARS: usize = 200;
const MAX_SEGMENTS: usize = 4;
const MAX_TITLE_CHARS: usize = 120;
const MAX_TYPE_CHARS: usize = 40;
const MAX_DESC_CHARS: usize = 300;
const MAX_TAGS: usize = 10;
const MAX_TAG_CHARS: usize = 40;
pub(crate) const MAX_CONTENT_EXTRA: usize = 4_000;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeStatus {
    pub data_dir: Option<String>,
    pub available: bool,
    pub pages: usize,
    pub skills: Vec<super::skills::SkillInfo>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PagePayload {
    pub path: String,
    pub before: Option<String>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPage {
    pub path: String,
    pub body: String,
    pub title: Option<String>,
    pub page_type: Option<String>,
    pub description: Option<String>,
    pub tags: Vec<String>,
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub async fn data_dir(pool: &SqlitePool) -> Result<Option<PathBuf>, String> {
    let raw = crate::db::load_setting(pool, DATA_DIR_KEY)
        .await
        .map_err(|_| INTERNAL_MSG.to_string())?;
    Ok(raw.filter(|s| !s.is_empty()).map(PathBuf::from))
}

pub fn knowledge_dir(data: &Path) -> PathBuf {
    data.join("Knowledge")
}

pub fn backups_dir(data: &Path) -> PathBuf {
    data.join("Backups")
}

pub(crate) fn ensure_real_dir(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || projects::is_reparse_point(&meta) {
                return Err(LINK_MSG.to_string());
            }
            if !meta.is_dir() {
                return Err(NOT_DIR_MSG.to_string());
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(path).map_err(|_| SUBDIR_MSG.to_string())
        }
        Err(_) => Err(SUBDIR_MSG.to_string()),
    }
}

fn check_and_prepare_dir(chosen: &Path, home: Option<&Path>) -> Result<String, String> {
    if chosen.as_os_str().is_empty() || !chosen.is_absolute() {
        return Err(NOT_ABS_MSG.to_string());
    }
    let meta = std::fs::metadata(chosen).map_err(|_| MISSING_DIR_MSG.to_string())?;
    if !meta.is_dir() {
        return Err(NOT_DIR_MSG.to_string());
    }
    let canonical_raw = std::fs::canonicalize(chosen).map_err(|_| MISSING_DIR_MSG.to_string())?;
    let canonical_str =
        local_docs::plain_path(&canonical_raw).ok_or_else(|| INVALID_PATH_MSG.to_string())?;
    let canonical = PathBuf::from(&canonical_str);
    if !canonical.is_dir() {
        return Err(NOT_DIR_MSG.to_string());
    }
    if canonical.parent().is_none() {
        return Err(ROOT_MSG.to_string());
    }
    if let Some(home) = home {
        let home_canon = std::fs::canonicalize(home)
            .ok()
            .and_then(|p| local_docs::plain_path(&p))
            .map(PathBuf::from);
        if home_canon.as_deref() == Some(canonical.as_path()) || home == canonical.as_path() {
            return Err(HOME_MSG.to_string());
        }
    }
    ensure_real_dir(&knowledge_dir(&canonical))?;
    ensure_real_dir(&backups_dir(&canonical))?;
    super::skills::init_dir(&canonical)?;
    Ok(canonical_str)
}

pub async fn set_data_dir(pool: &SqlitePool, chosen: PathBuf, now: &str) -> Result<(), String> {
    let canonical_str = tokio::task::spawn_blocking(move || {
        let home = projects::home_dir();
        check_and_prepare_dir(&chosen, home.as_deref())
    })
    .await
    .map_err(|_| INTERNAL_MSG.to_string())??;

    let prev = data_dir(pool).await?;
    crate::db::save_setting(pool, DATA_DIR_KEY, &canonical_str)
        .await
        .map_err(|_| INTERNAL_MSG.to_string())?;

    let new_knowledge = knowledge_dir(Path::new(&canonical_str));
    let new_loc =
        local_docs::plain_path(&new_knowledge).ok_or_else(|| INVALID_PATH_MSG.to_string())?;

    if let Some(prev_data) = prev {
        let prev_knowledge = knowledge_dir(&prev_data);
        if let Some(prev_loc) = local_docs::plain_path(&prev_knowledge) {
            if prev_loc != new_loc {
                ddb::remove_docs_source(pool, &ddb::local_source_id(&prev_loc))
                    .await
                    .map_err(|_| INTERNAL_MSG.to_string())?;
            }
        }
    }

    ensure_source(pool, &new_knowledge, now).await?;
    Ok(())
}

pub async fn clear_data_dir(pool: &SqlitePool) -> Result<(), String> {
    if let Some(prev_data) = data_dir(pool).await? {
        let prev_knowledge = knowledge_dir(&prev_data);
        if let Some(prev_loc) = local_docs::plain_path(&prev_knowledge) {
            ddb::remove_docs_source(pool, &ddb::local_source_id(&prev_loc))
                .await
                .map_err(|_| INTERNAL_MSG.to_string())?;
        }
    }
    sqlx::query("DELETE FROM settings WHERE key = ?1")
        .bind(DATA_DIR_KEY)
        .execute(pool)
        .await
        .map_err(|_| INTERNAL_MSG.to_string())?;
    Ok(())
}

async fn ensure_source(
    pool: &SqlitePool,
    knowledge: &Path,
    now: &str,
) -> Result<DocsSource, String> {
    let location = local_docs::plain_path(knowledge).ok_or_else(|| INVALID_PATH_MSG.to_string())?;
    ddb::insert_local_docs_source(pool, SOURCE_NAME, &location, now)
        .await
        .map_err(|_| INTERNAL_MSG.to_string())?;
    ddb::load_docs_source(pool, &ddb::local_source_id(&location))
        .await
        .map_err(|_| INTERNAL_MSG.to_string())?
        .ok_or_else(|| INTERNAL_MSG.to_string())
}

pub async fn refresh_index(
    pool: &SqlitePool,
    now: &str,
) -> Result<(DocsSource, IndexStats), String> {
    let data = data_dir(pool)
        .await?
        .ok_or_else(|| NOT_SET_MSG.to_string())?;
    let knowledge = knowledge_dir(&data);
    let source = ensure_source(pool, &knowledge, now).await?;
    let stats = index_source(pool, &source, &mut |_, _| {})
        .await
        .map_err(|e| match e {
            CmdError::DocsFolderUnavailable => UNAVAILABLE_MSG.to_string(),
            _ => INTERNAL_MSG.to_string(),
        })?;
    Ok((source, stats))
}

fn is_reserved_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("index.md") || name.eq_ignore_ascii_case("log.md")
}

fn is_md_name(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("md"))
}

pub async fn status(pool: &SqlitePool) -> Result<KnowledgeStatus, String> {
    let Some(data) = data_dir(pool).await? else {
        return Ok(KnowledgeStatus {
            data_dir: None,
            available: false,
            pages: 0,
            skills: Vec::new(),
        });
    };
    let data_str = local_docs::plain_path(&data).ok_or_else(|| INVALID_PATH_MSG.to_string())?;
    let knowledge = knowledge_dir(&data);
    let skills_root = super::skills::skills_dir(&data);
    let (available, pages, skills) = tokio::task::spawn_blocking(move || {
        let Ok(scan) = local_docs::scan_folder(&knowledge) else {
            return (false, 0, Vec::new());
        };
        let count = scan
            .nodes
            .into_iter()
            .filter(|n| n.kind == "blob" && is_md_name(&n.name) && !is_reserved_name(&n.name))
            .count();
        let skills = super::skills::list_at(&skills_root);
        (true, count, skills)
    })
    .await
    .map_err(|_| INTERNAL_MSG.to_string())?;
    Ok(KnowledgeStatus {
        data_dir: Some(data_str),
        available,
        pages,
        skills,
    })
}

pub(crate) fn is_windows_device_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (bytes.starts_with(b"COM") || bytes.starts_with(b"LPT"))
        && matches!(bytes[3], b'1'..=b'9')
}

pub fn check_page_path(raw: &str) -> Result<String, String> {
    if raw.is_empty()
        || raw.chars().count() > MAX_PATH_CHARS
        || raw.starts_with('/')
        || raw.ends_with('/')
        || raw.contains('\\')
        || raw.contains(':')
        || raw.contains("..")
        || !raw.ends_with(".md")
    {
        return Err(BAD_PATH_MSG.to_string());
    }
    let segments: Vec<&str> = raw.split('/').collect();
    if segments.is_empty() || segments.len() > MAX_SEGMENTS {
        return Err(BAD_PATH_MSG.to_string());
    }
    for seg in &segments {
        if seg.is_empty()
            || seg.starts_with('.')
            || seg.starts_with(' ')
            || seg.ends_with('.')
            || seg.ends_with(' ')
            || seg.ends_with(" .md")
            || !seg
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        {
            return Err(BAD_PATH_MSG.to_string());
        }
        let stem = seg.split('.').next().unwrap_or(seg);
        if is_windows_device_name(stem) {
            return Err(BAD_PATH_MSG.to_string());
        }
    }
    if let Some(last) = segments.last() {
        if is_reserved_name(last) {
            return Err(BAD_PATH_MSG.to_string());
        }
    }
    Ok(raw.to_string())
}

pub fn read_page_at(knowledge: &Path, rel: &str) -> Result<Option<String>, String> {
    let rel = check_page_path(rel)?;
    read_file_at(knowledge, &rel)
}

pub(crate) fn read_file_at(root: &Path, rel: &str) -> Result<Option<String>, String> {
    std::fs::read_dir(root).map_err(|_| UNAVAILABLE_MSG.to_string())?;

    let segments: Vec<&str> = rel.split('/').collect();
    let mut cur = root.to_path_buf();
    for (i, seg) in segments.iter().enumerate() {
        cur.push(seg);
        let is_last = i + 1 == segments.len();
        match std::fs::symlink_metadata(&cur) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(UNREADABLE_PAGE_MSG.to_string()),
            Ok(meta) => {
                if meta.file_type().is_symlink() || projects::is_reparse_point(&meta) {
                    return Err(UNREADABLE_PAGE_MSG.to_string());
                }
                if is_last && !meta.is_file() {
                    return Err(UNREADABLE_PAGE_MSG.to_string());
                }
                if !is_last && !meta.is_dir() {
                    return Err(UNREADABLE_PAGE_MSG.to_string());
                }
            }
        }
    }

    let Some((full, _format)) = local_docs::resolve_file(root, rel) else {
        return Err(UNREADABLE_PAGE_MSG.to_string());
    };
    local_docs::read_text(&full)
        .map(Some)
        .ok_or_else(|| UNREADABLE_PAGE_MSG.to_string())
}

/// Read any page the search can return, including files the owner named freely
/// (`My notes (2).md`), which `check_page_path` would refuse for writing.
pub fn read_found_page(knowledge: &Path, rel: &str) -> Result<Option<String>, String> {
    std::fs::read_dir(knowledge).map_err(|_| UNAVAILABLE_MSG.to_string())?;
    Ok(local_docs::resolve_file(knowledge, rel)
        .filter(|(_, format)| *format != local_docs::DocFormat::Pdf)
        .and_then(|(full, _)| local_docs::read_text(&full)))
}

fn generated_line(now: &str) -> Result<String, String> {
    let by = serde_json::to_string(&format!("astryn/{}", env!("CARGO_PKG_VERSION")))
        .map_err(|_| INTERNAL_MSG.to_string())?;
    let at = serde_json::to_string(now).map_err(|_| INTERNAL_MSG.to_string())?;
    Ok(format!("generated: {{ by: {by}, at: {at} }}"))
}

fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name)
}

fn new_frontmatter(
    title: &str,
    page_type: Option<&str>,
    description: Option<&str>,
    tags: &[String],
    now: &str,
) -> Result<String, String> {
    let kind = page_type
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Note");
    let kind_q = serde_json::to_string(kind).map_err(|_| INTERNAL_MSG.to_string())?;
    let title_q = serde_json::to_string(title).map_err(|_| INTERNAL_MSG.to_string())?;

    let mut out = String::from("---\n");
    out.push_str(&format!("type: {kind_q}\n"));
    out.push_str(&format!("title: {title_q}\n"));
    if let Some(desc) = description.map(str::trim).filter(|s| !s.is_empty()) {
        let desc_q = serde_json::to_string(desc).map_err(|_| INTERNAL_MSG.to_string())?;
        out.push_str(&format!("description: {desc_q}\n"));
    }
    let clean_tags: Vec<&str> = tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect();
    if !clean_tags.is_empty() {
        let encoded: Vec<String> = clean_tags
            .iter()
            .map(serde_json::to_string)
            .collect::<Result<_, _>>()
            .map_err(|_| INTERNAL_MSG.to_string())?;
        out.push_str(&format!("tags: [{}]\n", encoded.join(", ")));
    }
    out.push_str(&generated_line(now)?);
    out.push_str("\n---\n");
    Ok(out)
}

/// Returns the frontmatter slice from byte 0 up to and including the closing
/// `---` line (and its line ending, if present).
pub(crate) fn split_frontmatter(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let after_open = if bytes.starts_with(b"---\r\n") {
        5
    } else if bytes.starts_with(b"---\n") {
        4
    } else {
        return None;
    };
    let mut pos = after_open;
    while pos < bytes.len() {
        let rest = &text[pos..];
        let (line, next_pos) = match rest.find('\n') {
            Some(rel_nl) => {
                let raw_line = &rest[..rel_nl];
                let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
                (line, pos + rel_nl + 1)
            }
            None => {
                let line = rest.strip_suffix('\r').unwrap_or(rest);
                (line, bytes.len())
            }
        };
        if line == "---" {
            return Some(&text[..next_pos]);
        }
        pos = next_pos;
    }
    None
}

fn replace_generated_line(frontmatter: &str, now: &str) -> Result<String, String> {
    let new_gen = generated_line(now)?;
    let mut out = String::with_capacity(frontmatter.len() + new_gen.len());
    let mut pos = 0;
    let bytes = frontmatter.as_bytes();
    while pos < bytes.len() {
        let rest = &frontmatter[pos..];
        let (line, ending, next_pos) = match rest.find('\n') {
            Some(rel_nl) => {
                let raw_line = &rest[..rel_nl];
                if let Some(stripped) = raw_line.strip_suffix('\r') {
                    (stripped, "\r\n", pos + rel_nl + 1)
                } else {
                    (raw_line, "\n", pos + rel_nl + 1)
                }
            }
            None => (rest, "", bytes.len()),
        };
        if let Some(after) = line.strip_prefix("generated:") {
            let val = after.trim();
            if val.starts_with('{') && val.ends_with('}') {
                out.push_str(&new_gen);
                out.push_str(ending);
                pos = next_pos;
                continue;
            }
        }
        out.push_str(line);
        out.push_str(ending);
        pos = next_pos;
    }
    Ok(out)
}

pub fn build_page(before: Option<&str>, args: &NewPage, now: &str) -> Result<String, String> {
    let normalized = args.body.replace("\r\n", "\n");
    let body = normalized.trim();
    match before {
        None => {
            let title = args
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| TITLE_REQUIRED_MSG.to_string())?;
            let fm = new_frontmatter(
                title,
                args.page_type.as_deref(),
                args.description.as_deref(),
                &args.tags,
                now,
            )?;
            Ok(format!("{fm}\n{body}\n"))
        }
        Some(existing) => {
            if existing.chars().count() > MAX_PAGE_CHARS {
                return Err(PAGE_TOO_LONG_MSG.to_string());
            }
            let fm = match split_frontmatter(existing) {
                Some(block) => {
                    let mut updated = replace_generated_line(block, now)?;
                    if !updated.ends_with('\n') {
                        updated.push('\n');
                    }
                    updated
                }
                None => {
                    let title = args
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| file_stem(&args.path));
                    new_frontmatter(
                        title,
                        args.page_type.as_deref(),
                        args.description.as_deref(),
                        &args.tags,
                        now,
                    )?
                }
            };
            let page = format!("{fm}\n{body}\n");
            // Keep Windows line endings, so the shown change is only what changed.
            Ok(if existing.contains("\r\n") {
                page.replace("\r\n", "\n").replace('\n', "\r\n")
            } else {
                page
            })
        }
    }
}

pub(crate) fn check_one_line(
    raw: &str,
    label: &str,
    min: usize,
    max: usize,
) -> Result<String, String> {
    if raw.chars().any(char::is_control) {
        return Err(format!(
            "{label} must be one line without control characters."
        ));
    }
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len < min || len > max {
        if min == 0 {
            return Err(format!("{label} must be at most {max} characters."));
        }
        return Err(format!("{label} must be {min} to {max} characters."));
    }
    Ok(trimmed.to_string())
}

fn optional_one_line(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    label: &str,
    min: usize,
    max: usize,
) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let raw = v.as_str().ok_or_else(|| tools::INVALID_ARGS.to_string())?;
            let cleaned = check_one_line(raw, label, min, max)?;
            Ok((!cleaned.is_empty()).then_some(cleaned))
        }
    }
}

fn parse_new_page_args(args: &Value) -> Result<NewPage, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "path" | "body" | "title" | "type" | "description" | "tags"
        ) {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }

    let raw_path = obj
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
    let path = check_page_path(raw_path)?;

    let raw_body = obj
        .get("body")
        .and_then(Value::as_str)
        .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
    if raw_body
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("Body must not contain control characters.".to_string());
    }
    let normalized_body = raw_body.replace("\r\n", "\n");
    let body = normalized_body.trim();
    // A page read back with its header must not end up with two headers.
    let body = split_frontmatter(body)
        .map_or(body, |header| &body[header.len()..])
        .trim();
    let body_len = body.chars().count();
    if body_len == 0 || body_len > MAX_PAGE_CHARS {
        return Err("Body must be 1 to 20,000 characters.".to_string());
    }

    let title = optional_one_line(obj, "title", "Title", 1, MAX_TITLE_CHARS)?;
    let page_type = optional_one_line(obj, "type", "Type", 1, MAX_TYPE_CHARS)?;
    let description = optional_one_line(obj, "description", "Description", 0, MAX_DESC_CHARS)?;

    let tags = match obj.get("tags") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => {
            let list = v
                .as_array()
                .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
            if list.len() > MAX_TAGS {
                return Err("At most 10 tags are allowed.".to_string());
            }
            let mut out = Vec::with_capacity(list.len());
            for item in list {
                let raw = item
                    .as_str()
                    .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
                out.push(check_one_line(raw, "Each tag", 1, MAX_TAG_CHARS)?);
            }
            out
        }
    };

    Ok(NewPage {
        path,
        body: body.to_string(),
        title,
        page_type,
        description,
        tags,
    })
}

pub async fn prepare_save(
    pool: &SqlitePool,
    args: &Value,
    now: &str,
) -> Result<PagePayload, String> {
    let parsed = parse_new_page_args(args)?;
    let data = data_dir(pool)
        .await?
        .ok_or_else(|| NOT_SET_MSG.to_string())?;
    let knowledge = knowledge_dir(&data);
    let path_for_read = parsed.path.clone();
    let before = tokio::task::spawn_blocking(move || read_page_at(&knowledge, &path_for_read))
        .await
        .map_err(|_| INTERNAL_MSG.to_string())??;

    let content = build_page(before.as_deref(), &parsed, now)?;
    if before.as_deref() == Some(content.as_str()) {
        return Err(NOTHING_CHANGED_MSG.to_string());
    }

    Ok(PagePayload {
        path: parsed.path,
        before,
        content,
    })
}

pub fn validate_payload(args: &Value) -> Result<PagePayload, String> {
    let payload: PagePayload =
        serde_json::from_value(args.clone()).map_err(|_| tools::INVALID_ARGS.to_string())?;
    let checked = check_page_path(&payload.path)?;
    if checked != payload.path {
        return Err(tools::INVALID_ARGS.to_string());
    }
    let len = payload.content.chars().count();
    if len == 0 || len > MAX_PAGE_CHARS + MAX_CONTENT_EXTRA {
        return Err("Page content is empty or too long.".to_string());
    }
    Ok(payload)
}

fn backup_stamp(now: OffsetDateTime) -> String {
    let utc = now.to_offset(UtcOffset::UTC);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        utc.year(),
        utc.month() as u8,
        utc.day(),
        utc.hour(),
        utc.minute(),
        utc.second()
    )
}

fn temp_file_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(".astryn-{nanos}-{seq}.tmp")
}

fn create_safe_parents(root: &Path, dir_segments: &[&str]) -> Result<PathBuf, String> {
    let mut cur = root.to_path_buf();
    for seg in dir_segments {
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || projects::is_reparse_point(&meta) {
                    return Err(SUBDIR_LINK_MSG.to_string());
                }
                if !meta.is_dir() {
                    return Err(WRITE_FAILED_MSG.to_string());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&cur).map_err(|_| WRITE_FAILED_MSG.to_string())?;
            }
            Err(_) => return Err(WRITE_FAILED_MSG.to_string()),
        }
    }
    let root_canon = std::fs::canonicalize(root).map_err(|_| UNAVAILABLE_MSG.to_string())?;
    let parent_canon = std::fs::canonicalize(&cur).map_err(|_| WRITE_FAILED_MSG.to_string())?;
    if !parent_canon.starts_with(&root_canon) {
        return Err(SUBDIR_LINK_MSG.to_string());
    }
    Ok(parent_canon)
}

pub(crate) fn save_file_at(
    data: &Path,
    root: &Path,
    backup_subdir: &str,
    rel: &str,
    payload: &PagePayload,
    now: OffsetDateTime,
) -> Result<(), String> {
    std::fs::read_dir(root).map_err(|_| UNAVAILABLE_MSG.to_string())?;

    let current = read_file_at(root, rel)?;
    if current != payload.before {
        return Err(PAGE_CHANGED_MSG.to_string());
    }

    let segments: Vec<&str> = rel.split('/').collect();
    let (&file_name, parent_segments) = segments
        .split_last()
        .ok_or_else(|| INTERNAL_MSG.to_string())?;

    if payload.before.is_some() {
        let Some((src, _)) = local_docs::resolve_file(root, rel) else {
            return Err(BACKUP_FAILED_MSG.to_string());
        };
        let backups_root = backups_dir(data);
        let backup_base = backups_root.join(backup_subdir);
        let stem = rel
            .strip_suffix(".md")
            .ok_or_else(|| INTERNAL_MSG.to_string())?;
        let backup_rel = format!("{stem}.{}.md", backup_stamp(now));
        let backup_segs: Vec<&str> = backup_rel.split('/').collect();
        let (&backup_name, backup_parents) = backup_segs
            .split_last()
            .ok_or_else(|| INTERNAL_MSG.to_string())?;
        ensure_real_dir(&backups_root).map_err(|_| BACKUP_FAILED_MSG.to_string())?;
        ensure_real_dir(&backup_base).map_err(|_| BACKUP_FAILED_MSG.to_string())?;
        let backup_parent = create_safe_parents(&backup_base, backup_parents)
            .map_err(|_| BACKUP_FAILED_MSG.to_string())?;
        std::fs::copy(&src, backup_parent.join(backup_name))
            .map_err(|_| BACKUP_FAILED_MSG.to_string())?;
    }

    let parent_canon = create_safe_parents(root, parent_segments)?;
    let target = parent_canon.join(file_name);

    let tmp_path = parent_canon.join(temp_file_name());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|_| WRITE_FAILED_MSG.to_string())?;
    let mut guard = TempFileGuard(Some(tmp_path.clone()));
    file.write_all(payload.content.as_bytes())
        .map_err(|_| WRITE_FAILED_MSG.to_string())?;
    file.sync_all().map_err(|_| WRITE_FAILED_MSG.to_string())?;
    drop(file);

    if payload.before.is_none() {
        match std::fs::symlink_metadata(&target) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) => return Err(PAGE_CHANGED_MSG.to_string()),
            Err(_) => return Err(WRITE_FAILED_MSG.to_string()),
        }
    }

    std::fs::rename(&tmp_path, &target).map_err(|_| WRITE_FAILED_MSG.to_string())?;
    guard.disarm();
    Ok(())
}

fn save_page_at(data: &Path, payload: &PagePayload, now: OffsetDateTime) -> Result<String, String> {
    let rel = check_page_path(&payload.path)?;
    let knowledge = knowledge_dir(data);
    save_file_at(data, &knowledge, "Knowledge", &rel, payload, now)?;
    Ok(format!("Saved knowledge page {rel}."))
}

pub async fn save_page(
    pool: &SqlitePool,
    payload: PagePayload,
    now: OffsetDateTime,
) -> Result<String, String> {
    let data = data_dir(pool)
        .await?
        .ok_or_else(|| NOT_SET_MSG.to_string())?;
    tokio::task::spawn_blocking(move || save_page_at(&data, &payload, now))
        .await
        .map_err(|_| INTERNAL_MSG.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc_search::search::search_hybrid;
    use serde_json::json;
    use time::macros::datetime;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    #[test]
    fn check_page_path_accepts_valid_and_rejects_bad_paths() {
        for good in [
            "note.md",
            "people/alice.md",
            "a/b/c/d.md",
            "notes/My Page - v1.2_draft.md",
            "বাংলা/নোট.md",
            "config.md",
            "index/notes.md",
            "log/entry.md",
        ] {
            assert_eq!(check_page_path(good).as_deref(), Ok(good), "{good}");
        }

        let too_long = format!("{}.md", "a".repeat(198));
        assert!(check_page_path(&too_long).is_err());

        for bad in [
            "",
            "a.txt",
            "a.MD",
            "/a.md",
            "a/",
            "a//b.md",
            "../a.md",
            "a/../b.md",
            "a..b.md",
            "C:/a.md",
            "a:b.md",
            r"a\b.md",
            "a/b/c/d/e.md",
            "CON.md",
            "con.extra.md",
            "PRN/a.md",
            "aux.md",
            "NUL.md",
            "COM1.md",
            "lpt9.md",
            "index.md",
            "notes/INDEX.md",
            "log.md",
            "notes/Log.md",
            ".hidden/a.md",
            "a/.draft.md",
            " lead.md",
            "trail .md",
            "trail./a.md",
            "a/b?.md",
        ] {
            assert!(check_page_path(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn build_page_formats_new_page_and_requires_title() {
        let now = "2026-12-31T15:37:22Z";
        let missing_title = NewPage {
            path: "a.md".into(),
            body: "  hello\r\nworld  ".into(),
            title: None,
            page_type: None,
            description: None,
            tags: vec![],
        };
        assert_eq!(
            build_page(None, &missing_title, now).unwrap_err(),
            TITLE_REQUIRED_MSG
        );

        let minimal = NewPage {
            title: Some("Alpha".into()),
            ..missing_title.clone()
        };
        let expected_by = format!("astryn/{}", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            build_page(None, &minimal, now).unwrap(),
            format!(
                "---\ntype: \"Note\"\ntitle: \"Alpha\"\ngenerated: {{ by: \"{expected_by}\", at: \"{now}\" }}\n---\n\nhello\nworld\n"
            )
        );

        let full = NewPage {
            path: "p/quoted.md".into(),
            body: "Body".into(),
            title: Some("Say \"hi\"".into()),
            page_type: Some("Decision".into()),
            description: Some("Short: summary".into()),
            tags: vec!["ops".into(), "team a".into()],
        };
        assert_eq!(
            build_page(None, &full, now).unwrap(),
            format!(
                "---\ntype: \"Decision\"\ntitle: \"Say \\\"hi\\\"\"\ndescription: \"Short: summary\"\ntags: [\"ops\", \"team a\"]\ngenerated: {{ by: \"{expected_by}\", at: \"{now}\" }}\n---\n\nBody\n"
            )
        );
    }

    #[test]
    fn build_page_updates_existing_keeping_unknown_keys_byte_for_byte() {
        let now = "2026-12-31T16:00:00Z";
        let expected_by = format!("astryn/{}", env!("CARGO_PKG_VERSION"));
        let existing = concat!(
            "---\r\n",
            "title: Original Title\r\n",
            "custom_key:   keep   me  # comment\r\n",
            "nested:\r\n",
            "  generated: { by: \"nested\", at: \"old\" }\r\n",
            "generated: { by: \"old/1.0\", at: \"2026-01-01T00:00:00Z\" }\r\n",
            "extra: [1, 2, 3]\r\n",
            "---\r\n",
            "Old body\r\n",
        );
        let args = NewPage {
            path: "notes/item.md".into(),
            body: "Updated body".into(),
            title: Some("Ignored Title".into()),
            page_type: Some("Ignored".into()),
            description: Some("Ignored".into()),
            tags: vec!["ignored".into()],
        };
        let out = build_page(Some(existing), &args, now).unwrap();
        let expected = format!(
            "---\r\ntitle: Original Title\r\ncustom_key:   keep   me  # comment\r\nnested:\r\n  generated: {{ by: \"nested\", at: \"old\" }}\r\ngenerated: {{ by: \"{expected_by}\", at: \"{now}\" }}\r\nextra: [1, 2, 3]\r\n---\r\n\r\nUpdated body\r\n"
        );
        assert_eq!(out, expected);

        // Existing page without frontmatter gets a new block, defaulting title to file stem.
        let no_fm = build_page(
            Some("Plain text"),
            &NewPage {
                path: "projects/roadmap.md".into(),
                body: "New body".into(),
                title: None,
                page_type: None,
                description: None,
                tags: vec![],
            },
            now,
        )
        .unwrap();
        assert!(no_fm.contains("title: \"roadmap\"\n"));
        assert!(no_fm.ends_with("\nNew body\n"));
    }

    #[test]
    fn a_header_sent_back_in_the_body_is_dropped() {
        let page = parse_new_page_args(&serde_json::json!({
            "path": "a.md",
            "body": "---\ntype: Note\ntitle: A\n---\n\nText\n"
        }))
        .unwrap();
        assert_eq!(page.body, "Text");
    }

    #[test]
    fn found_pages_open_under_any_name_but_never_outside() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Knowledge");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("My notes (2).md"), "Hi").unwrap();
        std::fs::write(dir.path().join("secret.md"), "No").unwrap();
        assert_eq!(
            read_found_page(&root, "My notes (2).md").unwrap(),
            Some("Hi".to_string())
        );
        assert_eq!(read_found_page(&root, "../secret.md").unwrap(), None);
        assert_eq!(
            read_found_page(&dir.path().join("gone"), "a.md").unwrap_err(),
            UNAVAILABLE_MSG
        );
    }

    #[test]
    fn build_page_keeps_windows_line_endings() {
        let args = NewPage {
            path: "a.md".into(),
            body: "one\ntwo".into(),
            title: None,
            page_type: None,
            description: None,
            tags: vec![],
        };
        let before = "---\r\ntype: Note\r\n---\r\n\r\none\r\n";
        assert_eq!(
            build_page(Some(before), &args, "2026-12-31T15:37:22Z").unwrap(),
            "---\r\ntype: Note\r\n---\r\n\r\none\r\ntwo\r\n"
        );
    }

    #[test]
    fn build_page_refuses_long_existing_page() {
        let existing = "x".repeat(MAX_PAGE_CHARS + 1);
        let args = NewPage {
            path: "long.md".into(),
            body: "short".into(),
            title: None,
            page_type: None,
            description: None,
            tags: vec![],
        };
        assert_eq!(
            build_page(Some(&existing), &args, "2026-12-31T16:00:00Z").unwrap_err(),
            PAGE_TOO_LONG_MSG
        );
    }

    #[tokio::test]
    async fn save_creates_nested_folders_updates_with_backup_and_is_searchable() {
        let (_db_dir, pool) = pool().await;
        let data = tempfile::tempdir().unwrap();
        let now_str = "2026-12-31T15:37:22Z";
        let now = datetime!(2026-12-31 15:37:22 UTC);

        set_data_dir(&pool, data.path().to_path_buf(), now_str)
            .await
            .unwrap();

        let prepared = prepare_save(
            &pool,
            &json!({
                "path": "guides/ops/runbook.md",
                "title": "Runbook",
                "body": "Restart the zephyrbridge service."
            }),
            now_str,
        )
        .await
        .unwrap();
        assert!(prepared.before.is_none());

        let msg = save_page(&pool, prepared.clone(), now).await.unwrap();
        assert_eq!(msg, "Saved knowledge page guides/ops/runbook.md.");

        let (source, stats) = refresh_index(&pool, now_str).await.unwrap();
        assert_eq!(stats.indexed, 1);

        let found = search_hybrid(&pool, None, "zephyrbridge", Some(&source.id), None, 10)
            .await
            .unwrap();
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].path, "guides/ops/runbook.md");

        // index.md and log.md are excluded from status page count.
        let kdir = knowledge_dir(data.path());
        std::fs::write(kdir.join("index.md"), "# Index").unwrap();
        std::fs::write(kdir.join("guides/log.md"), "# Log").unwrap();
        let st = status(&pool).await.unwrap();
        assert!(st.available);
        assert_eq!(st.pages, 1);

        // Update creates a backup copy in Backups/Knowledge.
        let update_args = json!({
            "path": "guides/ops/runbook.md",
            "body": "Updated zephyrbridge instructions."
        });
        let update_payload = prepare_save(&pool, &update_args, "2026-12-31T15:38:00Z")
            .await
            .unwrap();
        assert_eq!(
            update_payload.before.as_deref(),
            Some(prepared.content.as_str())
        );
        save_page(&pool, update_payload, datetime!(2026-12-31 15:38:00 UTC))
            .await
            .unwrap();

        let backup =
            backups_dir(data.path()).join("Knowledge/guides/ops/runbook.20261231-153800.md");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), prepared.content);
    }

    #[tokio::test]
    async fn save_refuses_stale_update_and_new_page_collision() {
        let (_db_dir, pool) = pool().await;
        let data = tempfile::tempdir().unwrap();
        let now_str = "2026-12-31T15:37:22Z";
        let now = datetime!(2026-12-31 15:37:22 UTC);
        set_data_dir(&pool, data.path().to_path_buf(), now_str)
            .await
            .unwrap();

        // New page whose file appeared after prepare_save.
        let new_payload = prepare_save(
            &pool,
            &json!({ "path": "fresh.md", "title": "Fresh", "body": "Mine" }),
            now_str,
        )
        .await
        .unwrap();
        let fresh_path = knowledge_dir(data.path()).join("fresh.md");
        std::fs::write(&fresh_path, "Appeared externally").unwrap();
        assert_eq!(
            save_page(&pool, new_payload, now).await.unwrap_err(),
            PAGE_CHANGED_MSG
        );
        assert_eq!(
            std::fs::read_to_string(&fresh_path).unwrap(),
            "Appeared externally"
        );

        // Existing page modified after prepare_save.
        let update_payload = prepare_save(
            &pool,
            &json!({ "path": "fresh.md", "body": "New content" }),
            now_str,
        )
        .await
        .unwrap();
        std::fs::write(&fresh_path, "Changed again").unwrap();
        assert_eq!(
            save_page(&pool, update_payload, now).await.unwrap_err(),
            PAGE_CHANGED_MSG
        );
        assert_eq!(
            std::fs::read_to_string(&fresh_path).unwrap(),
            "Changed again"
        );
    }

    #[tokio::test]
    async fn missing_folder_preserves_index_chunks() {
        let (_db_dir, pool) = pool().await;
        let data = tempfile::tempdir().unwrap();
        let now_str = "2026-12-31T15:37:22Z";
        set_data_dir(&pool, data.path().to_path_buf(), now_str)
            .await
            .unwrap();
        let kdir = knowledge_dir(data.path());
        std::fs::write(kdir.join("keep.md"), "# Keep\nstays indexed").unwrap();
        let (source, _) = refresh_index(&pool, now_str).await.unwrap();

        std::fs::remove_dir_all(&kdir).unwrap();
        let err = refresh_index(&pool, now_str).await.unwrap_err();
        assert_eq!(err, UNAVAILABLE_MSG);

        let chunks: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM doc_chunks WHERE source_id = ?1")
                .bind(&source.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(chunks > 0);
        assert!(!status(&pool).await.unwrap().available);
    }

    #[tokio::test]
    async fn changing_folder_removes_old_source_and_keeps_old_files() {
        let (_db_dir, pool) = pool().await;
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let now_str = "2026-12-31T15:37:22Z";

        set_data_dir(&pool, first.path().to_path_buf(), now_str)
            .await
            .unwrap();
        let first_data = data_dir(&pool).await.unwrap().unwrap();
        let first_k = knowledge_dir(&first_data);
        let first_page = first_k.join("old.md");
        std::fs::write(&first_page, "# Old").unwrap();
        let first_id = ddb::local_source_id(&local_docs::plain_path(&first_k).unwrap());
        assert!(ddb::load_docs_source(&pool, &first_id)
            .await
            .unwrap()
            .is_some());

        set_data_dir(&pool, second.path().to_path_buf(), now_str)
            .await
            .unwrap();
        let second_data = data_dir(&pool).await.unwrap().unwrap();
        let second_k = knowledge_dir(&second_data);
        let second_id = ddb::local_source_id(&local_docs::plain_path(&second_k).unwrap());

        assert!(ddb::load_docs_source(&pool, &first_id)
            .await
            .unwrap()
            .is_none());
        assert!(ddb::load_docs_source(&pool, &second_id)
            .await
            .unwrap()
            .is_some());
        assert!(first_page.exists());
    }
}
