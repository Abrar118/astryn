//! Owner-written assistant skills stored under `<data folder>/Skills/<name>/SKILL.md`
//! (YAML frontmatter with `name` and `description`, followed by Markdown instructions).
//! Skills are the owner's own standing instructions and can only be created or changed
//! through owner approval or direct editing on disk.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use time::OffsetDateTime;

use super::{knowledge, projects, tools};

pub const MAX_NAME_CHARS: usize = 40;
pub const MAX_SKILLS: usize = 30;
pub const MAX_DESC_CHARS: usize = 200;
pub const MAX_SKILL_CHARS: usize = 20_000;
const MAX_LIST_READ_BYTES: u64 = 8 * 1024;
const SKILL_FILE: &str = "SKILL.md";

const SUBDIR_MSG: &str = "Couldn't create the Skills folder.";
const NOT_DIR_MSG: &str = "Skills path must be a folder.";
const NOT_FOUND_MSG: &str = "There is no skill with that name.";
const TOO_LONG_MSG: &str = "That skill is too long.";
const BAD_NAME_MSG: &str = "Invalid skill name.";
const BAD_PATH_MSG: &str = "Invalid skill path.";
const MULTILINE_DESC_MSG: &str = "Edit that skill yourself, its description is on several lines.";

pub(crate) const STARTERS: [(&str, &str); 7] = [
    ("plan-my-day", include_str!("starter_skills/plan-my-day.md")),
    (
        "meeting-prep",
        include_str!("starter_skills/meeting-prep.md"),
    ),
    (
        "weekly-report",
        include_str!("starter_skills/weekly-report.md"),
    ),
    (
        "coding-brief",
        include_str!("starter_skills/coding-brief.md"),
    ),
    (
        "save-what-we-learned",
        include_str!("starter_skills/save-what-we-learned.md"),
    ),
    (
        "inbox-triage",
        include_str!("starter_skills/inbox-triage.md"),
    ),
    ("draft-reply", include_str!("starter_skills/draft-reply.md")),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
}

pub fn skills_dir(data: &Path) -> PathBuf {
    data.join("Skills")
}

/// Create `<data>/Skills` and write starter skills only if the folder did not
/// exist yet, so deleted starters never return and nothing is overwritten.
pub(crate) fn init_dir(data: &Path) -> Result<(), String> {
    let skills = skills_dir(data);
    match std::fs::symlink_metadata(&skills) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || projects::is_reparse_point(&meta) {
                return Err(knowledge::LINK_MSG.to_string());
            }
            if !meta.is_dir() {
                return Err(NOT_DIR_MSG.to_string());
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&skills).map_err(|_| SUBDIR_MSG.to_string())?;
            for (name, content) in STARTERS {
                let dir = skills.join(name);
                std::fs::create_dir(&dir).map_err(|_| SUBDIR_MSG.to_string())?;
                std::fs::write(dir.join(SKILL_FILE), content.as_bytes())
                    .map_err(|_| SUBDIR_MSG.to_string())?;
            }
            Ok(())
        }
        Err(_) => Err(SUBDIR_MSG.to_string()),
    }
}

/// 1-40 characters, lowercase a-z, 0-9 and single hyphens inside; not a Windows device name.
pub fn check_name(raw: &str) -> Result<String, String> {
    if raw.is_empty()
        || raw.len() > MAX_NAME_CHARS
        || raw.starts_with('-')
        || raw.ends_with('-')
        || raw.contains("--")
        || !raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || knowledge::is_windows_device_name(raw)
    {
        return Err(BAD_NAME_MSG.to_string());
    }
    Ok(raw.to_string())
}

pub fn check_skill_path(raw: &str) -> Result<String, String> {
    let Some(name) = raw.strip_suffix("/SKILL.md") else {
        return Err(BAD_PATH_MSG.to_string());
    };
    let valid = check_name(name)?;
    if format!("{valid}/{SKILL_FILE}") != raw {
        return Err(BAD_PATH_MSG.to_string());
    }
    Ok(valid)
}

fn split_lines_with_endings(text: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut pos = 0;
    let bytes = text.as_bytes();
    while pos < bytes.len() {
        let rest = &text[pos..];
        match rest.find('\n') {
            Some(rel_nl) => {
                let raw = &rest[..rel_nl];
                if let Some(stripped) = raw.strip_suffix('\r') {
                    out.push((stripped, "\r\n"));
                } else {
                    out.push((raw, "\n"));
                }
                pos += rel_nl + 1;
            }
            None => {
                if let Some(stripped) = rest.strip_suffix('\r') {
                    out.push((stripped, "\r"));
                } else {
                    out.push((rest, ""));
                }
                pos = bytes.len();
            }
        }
    }
    out
}

fn is_block_scalar_indicator(val: &str) -> bool {
    let mut chars = val.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '|' | '>') {
        return false;
    }
    chars.all(|c| matches!(c, '-' | '+' | '0'..='9'))
}

fn is_unclosed_quote(val: &str) -> bool {
    if val.starts_with('"') {
        !(val.len() >= 2 && val.ends_with('"'))
    } else if val.starts_with('\'') {
        !(val.len() >= 2 && val.ends_with('\''))
    } else {
        false
    }
}

fn description_is_multiline(val: &str, next_line: Option<&str>) -> bool {
    let v = val.trim();
    if is_block_scalar_indicator(v) || is_unclosed_quote(v) {
        return true;
    }
    next_line.is_some_and(|l| l.starts_with(' ') || l.starts_with('\t'))
}

fn parse_description_value(raw: &str) -> Option<String> {
    let v = raw.trim();
    if v.is_empty() {
        return None;
    }
    if v.starts_with('"') {
        if let Ok(parsed) = serde_json::from_str::<String>(v) {
            return Some(parsed);
        }
        return (v.len() >= 2 && v.ends_with('"')).then(|| v[1..v.len() - 1].to_string());
    }
    if v.starts_with('\'') {
        return (v.len() >= 2 && v.ends_with('\'')).then(|| v[1..v.len() - 1].replace("''", "'"));
    }
    Some(v.to_string())
}

fn clean_description(raw: &str) -> Option<String> {
    let mut cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    if let Some((cut, _)) = cleaned.char_indices().nth(MAX_DESC_CHARS) {
        cleaned.truncate(cut);
    }
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(crate) fn extract_description(text: &str) -> Option<String> {
    let fm = knowledge::split_frontmatter(text)?;
    let lines = split_lines_with_endings(fm);
    for (i, (line, _)) in lines.iter().enumerate() {
        if i == 0 || i + 1 >= lines.len() {
            continue;
        }
        if let Some(after) = line.strip_prefix("description:") {
            let next_line = (i + 2 < lines.len()).then_some(lines[i + 1].0);
            if description_is_multiline(after, next_line) {
                return None;
            }
            let parsed = parse_description_value(after)?;
            return clean_description(&parsed);
        }
    }
    None
}

fn read_prefix_utf8(path: &Path, max_bytes: u64) -> Option<String> {
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(max_bytes)
        .read_to_end(&mut buf)
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

pub(crate) fn list_at(skills_root: &Path) -> Vec<SkillInfo> {
    let Ok(root_meta) = std::fs::symlink_metadata(skills_root) else {
        return Vec::new();
    };
    if root_meta.file_type().is_symlink()
        || projects::is_reparse_point(&root_meta)
        || !root_meta.is_dir()
    {
        return Vec::new();
    }
    let Ok(root_canon) = std::fs::canonicalize(skills_root) else {
        return Vec::new();
    };
    let Ok(read_dir) = std::fs::read_dir(&root_canon) else {
        return Vec::new();
    };
    let mut names: Vec<String> = read_dir
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .collect();
    names.sort();

    let mut out = Vec::new();
    for name in names {
        if out.len() >= MAX_SKILLS {
            break;
        }
        if check_name(&name).is_err() {
            continue;
        }
        let dir_path = root_canon.join(&name);
        let Ok(dir_meta) = std::fs::symlink_metadata(&dir_path) else {
            continue;
        };
        if dir_meta.file_type().is_symlink()
            || projects::is_reparse_point(&dir_meta)
            || !dir_meta.is_dir()
        {
            continue;
        }
        let file_path = dir_path.join(SKILL_FILE);
        let Ok(file_meta) = std::fs::symlink_metadata(&file_path) else {
            continue;
        };
        if file_meta.file_type().is_symlink()
            || projects::is_reparse_point(&file_meta)
            || !file_meta.is_file()
        {
            continue;
        }
        let Ok(file_canon) = std::fs::canonicalize(&file_path) else {
            continue;
        };
        if !file_canon.starts_with(&root_canon) {
            continue;
        }
        let Some(head) = read_prefix_utf8(&file_canon, MAX_LIST_READ_BYTES) else {
            continue;
        };
        let Some(description) = extract_description(&head) else {
            continue;
        };
        out.push(SkillInfo { name, description });
    }
    out
}

pub async fn list(pool: &SqlitePool) -> Vec<SkillInfo> {
    let Ok(Some(data)) = knowledge::data_dir(pool).await else {
        return Vec::new();
    };
    let skills_root = skills_dir(&data);
    tokio::task::spawn_blocking(move || list_at(&skills_root))
        .await
        .unwrap_or_default()
}

fn read_raw_at(skills_root: &Path, name: &str) -> Result<Option<String>, String> {
    match std::fs::symlink_metadata(skills_root) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || projects::is_reparse_point(&meta) || !meta.is_dir()
            {
                return Ok(None);
            }
        }
        Err(_) => return Ok(None),
    }
    let rel = format!("{name}/{SKILL_FILE}");
    knowledge::read_file_at(skills_root, &rel)
}

fn read_at(skills_root: &Path, name: &str) -> Result<String, String> {
    let name = check_name(name)?;
    let raw = read_raw_at(skills_root, &name)?.ok_or_else(|| NOT_FOUND_MSG.to_string())?;
    let body = match knowledge::split_frontmatter(&raw) {
        Some(fm) => &raw[fm.len()..],
        None => raw.as_str(),
    };
    let body = body.trim();
    if body.chars().count() > MAX_SKILL_CHARS {
        return Err(TOO_LONG_MSG.to_string());
    }
    Ok(body.to_string())
}

pub async fn read(pool: &SqlitePool, name: &str) -> Result<String, String> {
    let name = check_name(name)?;
    let Some(data) = knowledge::data_dir(pool).await? else {
        return Err(NOT_FOUND_MSG.to_string());
    };
    let skills_root = skills_dir(&data);
    tokio::task::spawn_blocking(move || read_at(&skills_root, &name))
        .await
        .map_err(|_| knowledge::INTERNAL_MSG.to_string())?
}

fn replace_description_line(frontmatter: &str, desc_q: &str) -> Result<String, String> {
    let lines = split_lines_with_endings(frontmatter);
    let default_ending = lines
        .first()
        .map(|(_, e)| *e)
        .filter(|e| !e.is_empty())
        .unwrap_or("\n");
    let mut out = String::with_capacity(frontmatter.len() + desc_q.len() + 16);
    let mut replaced = false;
    for (i, (line, ending)) in lines.iter().enumerate() {
        let is_inner = i > 0 && i + 1 < lines.len();
        let is_close = i + 1 == lines.len();
        if is_inner {
            if let Some(after) = line.strip_prefix("description:") {
                let next_line = (i + 2 < lines.len()).then_some(lines[i + 1].0);
                if description_is_multiline(after, next_line) {
                    return Err(MULTILINE_DESC_MSG.to_string());
                }
                out.push_str("description: ");
                out.push_str(desc_q);
                out.push_str(ending);
                replaced = true;
                continue;
            }
        }
        if is_close && !replaced {
            out.push_str("description: ");
            out.push_str(desc_q);
            out.push_str(default_ending);
        }
        out.push_str(line);
        out.push_str(ending);
    }
    Ok(out)
}

pub(crate) fn build_skill(
    before: Option<&str>,
    name: &str,
    description: &str,
    instructions: &str,
) -> Result<String, String> {
    let desc_q =
        serde_json::to_string(description).map_err(|_| knowledge::INTERNAL_MSG.to_string())?;
    let normalized = instructions.replace("\r\n", "\n");
    let body = normalized.trim();
    match before {
        None => Ok(format!(
            "---\nname: {name}\ndescription: {desc_q}\n---\n\n{body}\n"
        )),
        Some(existing) => {
            if existing.chars().count() > MAX_SKILL_CHARS + knowledge::MAX_CONTENT_EXTRA {
                return Err(TOO_LONG_MSG.to_string());
            }
            let fm = match knowledge::split_frontmatter(existing) {
                Some(block) => {
                    let mut updated = replace_description_line(block, &desc_q)?;
                    if !updated.ends_with('\n') {
                        updated.push('\n');
                    }
                    updated
                }
                None => format!("---\nname: {name}\ndescription: {desc_q}\n---\n"),
            };
            let skill = format!("{fm}\n{body}\n");
            Ok(if existing.contains("\r\n") {
                skill.replace("\r\n", "\n").replace('\n', "\r\n")
            } else {
                skill
            })
        }
    }
}

fn parse_save_args(args: &Value) -> Result<(String, String, String), String> {
    let obj = args
        .as_object()
        .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "name" | "description" | "instructions") {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    let raw_name = obj
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
    let name = check_name(raw_name)?;

    let raw_desc = obj
        .get("description")
        .and_then(Value::as_str)
        .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
    let description = knowledge::check_one_line(raw_desc, "Description", 1, MAX_DESC_CHARS)?;

    let raw_instructions = obj
        .get("instructions")
        .and_then(Value::as_str)
        .ok_or_else(|| tools::INVALID_ARGS.to_string())?;
    if raw_instructions
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err("Instructions must not contain control characters.".to_string());
    }
    let normalized = raw_instructions.replace("\r\n", "\n");
    let body = normalized.trim();
    let body = knowledge::split_frontmatter(body)
        .map_or(body, |header| &body[header.len()..])
        .trim();
    let len = body.chars().count();
    if len == 0 || len > MAX_SKILL_CHARS {
        return Err("Instructions must be 1 to 20,000 characters.".to_string());
    }

    Ok((name, description, body.to_string()))
}

pub async fn prepare_save(
    pool: &SqlitePool,
    args: &Value,
) -> Result<knowledge::PagePayload, String> {
    let (name, description, instructions) = parse_save_args(args)?;
    let data = knowledge::data_dir(pool)
        .await?
        .ok_or_else(|| knowledge::NOT_SET_MSG.to_string())?;
    let rel = format!("{name}/{SKILL_FILE}");
    let name_for_read = name.clone();
    let before = tokio::task::spawn_blocking(move || {
        std::fs::read_dir(&data).map_err(|_| knowledge::UNAVAILABLE_MSG.to_string())?;
        let skills_root = skills_dir(&data);
        match std::fs::symlink_metadata(&skills_root) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || projects::is_reparse_point(&meta) {
                    return Err(knowledge::LINK_MSG.to_string());
                }
                if !meta.is_dir() {
                    return Err(NOT_DIR_MSG.to_string());
                }
                let rel = format!("{name_for_read}/{SKILL_FILE}");
                knowledge::read_file_at(&skills_root, &rel)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(knowledge::UNAVAILABLE_MSG.to_string()),
        }
    })
    .await
    .map_err(|_| knowledge::INTERNAL_MSG.to_string())??;

    let content = build_skill(before.as_deref(), &name, &description, &instructions)?;
    if before.as_deref() == Some(content.as_str()) {
        return Err(knowledge::NOTHING_CHANGED_MSG.to_string());
    }

    Ok(knowledge::PagePayload {
        path: rel,
        before,
        content,
    })
}

pub fn validate_payload(args: &Value) -> Result<knowledge::PagePayload, String> {
    let payload: knowledge::PagePayload =
        serde_json::from_value(args.clone()).map_err(|_| tools::INVALID_ARGS.to_string())?;
    check_skill_path(&payload.path)?;
    let len = payload.content.chars().count();
    if len == 0 || len > MAX_SKILL_CHARS + knowledge::MAX_CONTENT_EXTRA {
        return Err("Skill content is empty or too long.".to_string());
    }
    Ok(payload)
}

fn save_skill_at(
    data: &Path,
    payload: &knowledge::PagePayload,
    now: OffsetDateTime,
) -> Result<String, String> {
    let name = check_skill_path(&payload.path)?;
    let rel = format!("{name}/{SKILL_FILE}");
    std::fs::read_dir(data).map_err(|_| knowledge::UNAVAILABLE_MSG.to_string())?;
    let skills_root = skills_dir(data);
    knowledge::ensure_real_dir(&skills_root)?;
    knowledge::save_file_at(data, &skills_root, "Skills", &rel, payload, now)?;
    Ok(format!("Saved skill {name}."))
}

pub async fn save_skill(
    pool: &SqlitePool,
    payload: knowledge::PagePayload,
    now: OffsetDateTime,
) -> Result<String, String> {
    let data = knowledge::data_dir(pool)
        .await?
        .ok_or_else(|| knowledge::NOT_SET_MSG.to_string())?;
    tokio::task::spawn_blocking(move || save_skill_at(&data, &payload, now))
        .await
        .map_err(|_| knowledge::INTERNAL_MSG.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::datetime;

    async fn pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn write_skill(root: &Path, folder: &str, content: &str) {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SKILL_FILE), content).unwrap();
    }

    #[test]
    fn name_rule_accepts_valid_and_rejects_bad_names() {
        for good in [
            "a",
            "plan-my-day",
            "0-9",
            "com10",
            &"a".repeat(MAX_NAME_CHARS),
        ] {
            assert_eq!(check_name(good).as_deref(), Ok(good), "{good}");
        }
        for bad in [
            "",
            "-a",
            "a-",
            "a--b",
            "Plan",
            "a_b",
            "a/b",
            "../x",
            "a.b",
            "con",
            "prn",
            "aux",
            "nul",
            "com1",
            "lpt9",
            &"a".repeat(MAX_NAME_CHARS + 1),
        ] {
            assert!(check_name(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[tokio::test]
    async fn list_skips_bad_folders_reads_quotes_and_never_errors() {
        let (_db_dir, pool) = pool().await;
        // No data dir set -> empty list.
        assert!(list(&pool).await.is_empty());

        let data = tempfile::tempdir().unwrap();
        let skills_root = skills_dir(data.path());
        std::fs::create_dir(&skills_root).unwrap();

        // Valid skills with plain, single-quoted, double-quoted, control chars, and > 8KB body.
        write_skill(
            &skills_root,
            "alpha",
            "---\nname: alpha\ndescription: Plain summary\n---\n\nBody\n",
        );
        write_skill(
            &skills_root,
            "beta",
            "---\nname: beta\ndescription: 'It''s single quoted'\n---\n\nBody\n",
        );
        write_skill(
            &skills_root,
            "gamma",
            &format!(
                "---\nname: gamma\ndescription: \"Say \\\"hi\\\"\\u0007 {}\"\n---\n\n{}\n",
                "x".repeat(250),
                "b".repeat(12_000)
            ),
        );
        write_skill(
            &skills_root,
            "delta",
            "---\nname: delta\ndescription: |\n  Multi line\n  desc\n---\n\nBody\n",
        );

        // Bad folders / missing file / missing description.
        write_skill(
            &skills_root,
            "BadName",
            "---\nname: BadName\ndescription: Nope\n---\n\nBody\n",
        );
        write_skill(
            &skills_root,
            "con",
            "---\nname: con\ndescription: Device\n---\n\nBody\n",
        );
        write_skill(
            &skills_root,
            "no--double",
            "---\nname: no--double\ndescription: Double hyphen\n---\n\nBody\n",
        );
        std::fs::create_dir(skills_root.join("empty-dir")).unwrap();
        write_skill(&skills_root, "no-desc", "---\nname: no-desc\n---\n\nBody\n");
        std::fs::write(skills_root.join("stray.md"), "---\ndescription: No\n---\n").unwrap();

        let listed = list_at(&skills_root);
        let names: Vec<&str> = listed.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "beta", "gamma"]);
        assert_eq!(listed[0].description, "Plain summary");
        assert_eq!(listed[1].description, "It's single quoted");
        assert!(listed[2].description.starts_with("Say \"hi\" "));
        assert!(!listed[2].description.contains('\u{0007}'));
        assert_eq!(listed[2].description.chars().count(), MAX_DESC_CHARS);

        // Missing Skills folder -> empty list.
        assert!(list_at(&data.path().join("Missing")).is_empty());

        // Capped at 30.
        let many = tempfile::tempdir().unwrap();
        for i in 0..35 {
            write_skill(
                many.path(),
                &format!("s-{i:02}"),
                "---\ndescription: ok\n---\n\nHi\n",
            );
        }
        assert_eq!(list_at(many.path()).len(), MAX_SKILLS);
    }

    #[tokio::test]
    async fn starters_are_written_once_and_deleted_starter_never_returns() {
        let (_db_dir, pool) = pool().await;
        let data = tempfile::tempdir().unwrap();
        let now = "2026-12-31T10:00:00Z";

        knowledge::set_data_dir(&pool, data.path().to_path_buf(), now)
            .await
            .unwrap();
        let skills_root = skills_dir(data.path());
        for (name, _) in STARTERS {
            assert!(skills_root.join(name).join(SKILL_FILE).is_file(), "{name}");
        }
        assert_eq!(list(&pool).await.len(), STARTERS.len());

        // Delete one starter and edit another, then choose the same folder again.
        std::fs::remove_dir_all(skills_root.join("weekly-report")).unwrap();
        let edited = "---\nname: plan-my-day\ndescription: Custom\n---\n\nMy way.\n";
        std::fs::write(skills_root.join("plan-my-day").join(SKILL_FILE), edited).unwrap();

        knowledge::set_data_dir(&pool, data.path().to_path_buf(), now)
            .await
            .unwrap();
        assert!(!skills_root.join("weekly-report").exists());
        assert_eq!(
            std::fs::read_to_string(skills_root.join("plan-my-day").join(SKILL_FILE)).unwrap(),
            edited
        );
        assert_eq!(list(&pool).await.len(), STARTERS.len() - 1);
    }

    #[tokio::test]
    async fn read_refuses_traversal_unknown_and_too_long() {
        let (_db_dir, pool) = pool().await;
        let data = tempfile::tempdir().unwrap();
        knowledge::set_data_dir(&pool, data.path().to_path_buf(), "2026-12-31T10:00:00Z")
            .await
            .unwrap();

        assert!(read(&pool, "../x").await.is_err());
        assert_eq!(
            read(&pool, "does-not-exist").await.unwrap_err(),
            NOT_FOUND_MSG
        );

        let skills_root = skills_dir(data.path());
        write_skill(
            &skills_root,
            "too-long",
            &format!(
                "---\nname: too-long\ndescription: Long\n---\n\n{}\n",
                "a".repeat(MAX_SKILL_CHARS + 1)
            ),
        );
        assert_eq!(read(&pool, "too-long").await.unwrap_err(), TOO_LONG_MSG);

        write_skill(
            &skills_root,
            "short",
            "---\nname: short\ndescription: Short\n---\n\nStep one.\nStep two.\n",
        );
        assert_eq!(read(&pool, "short").await.unwrap(), "Step one.\nStep two.");
    }

    #[tokio::test]
    async fn save_skill_keeps_other_frontmatter_refuses_multiline_and_checks_path() {
        let (_db_dir, pool) = pool().await;
        let data = tempfile::tempdir().unwrap();
        let now_str = "2026-12-31T15:37:22Z";
        knowledge::set_data_dir(&pool, data.path().to_path_buf(), now_str)
            .await
            .unwrap();

        for bad_path in [
            "people/sam.md",
            "../x/SKILL.md",
            "a/b/SKILL.md",
            "con/SKILL.md",
        ] {
            assert!(validate_payload(&json!({
                "path": bad_path,
                "before": null,
                "content": "hi"
            }))
            .is_err());
        }

        // Existing skill with extra frontmatter lines keeps them and backs up the old file.
        let skills_root = skills_dir(data.path());
        let old = "---\nname: custom\ndescription: Old desc\ncustom_key: keep me\nmetadata:\n  description: nested\n---\n\nOld body.\n";
        write_skill(&skills_root, "custom", old);

        let payload = prepare_save(
            &pool,
            &json!({
                "name": "custom",
                "description": "New \"desc\"",
                "instructions": "New body."
            }),
        )
        .await
        .unwrap();
        assert_eq!(payload.path, "custom/SKILL.md");
        assert_eq!(payload.before.as_deref(), Some(old));
        assert_eq!(
            payload.content,
            "---\nname: custom\ndescription: \"New \\\"desc\\\"\"\ncustom_key: keep me\nmetadata:\n  description: nested\n---\n\nNew body.\n"
        );

        save_skill(&pool, payload, datetime!(2026-12-31 15:38:00 UTC))
            .await
            .unwrap();
        let backup =
            knowledge::backups_dir(data.path()).join("Skills/custom/SKILL.20261231-153800.md");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), old);

        // Multiline description is refused.
        write_skill(
            &skills_root,
            "multi",
            "---\nname: multi\ndescription: |\n  Line 1\n  Line 2\n---\n\nBody.\n",
        );
        assert_eq!(
            prepare_save(
                &pool,
                &json!({
                    "name": "multi",
                    "description": "One line",
                    "instructions": "Body."
                }),
            )
            .await
            .unwrap_err(),
            MULTILINE_DESC_MSG
        );
    }
}
