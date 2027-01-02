//! Reading and writing inside one picked folder. Blocking `std::fs`; callers run
//! it on `spawn_blocking`.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::kinds::{self, View};
use crate::assistant::projects::{home_dir, is_reparse_point};
use crate::db::docs::DocNode;
use crate::local_docs;

/// Text files larger than this are neither listed nor opened.
pub const TEXT_MAX_BYTES: u64 = local_docs::TEXT_MAX_BYTES;
pub const PDF_MAX_BYTES: u64 = local_docs::PDF_MAX_BYTES;

pub const BAD_FOLDER_MSG: &str = "That folder doesn't exist or can't be read.";
pub const ROOT_MSG: &str =
    "A drive root or your home folder can't be opened. Pick a folder inside it.";
pub const OUTSIDE_MSG: &str = "That path isn't a file this folder can open.";
pub const GONE_MSG: &str = "That file no longer exists.";
pub const EXISTS_MSG: &str = "A file with that name already exists.";
pub const CHANGED_MSG: &str = "The file changed on disk. Reload it first.";
pub const READ_ONLY_MSG: &str = "That file opens read-only.";
pub const TOO_BIG_MSG: &str = "That file is too large.";
pub const NOT_CREATABLE_MSG: &str = "That type of file can't be created.";
const WRITE_MSG: &str = "The file couldn't be written.";

/// Check a folder before adding it and again on every use. Returns its
/// canonical plain path.
pub fn check_root(path: &Path) -> Result<PathBuf, String> {
    check_root_with_home(path, home_dir().as_deref())
}

fn check_root_with_home(path: &Path, home: Option<&Path>) -> Result<PathBuf, String> {
    let bad = || BAD_FOLDER_MSG.to_string();
    if !path.is_absolute() {
        return Err(bad());
    }
    let meta = fs::symlink_metadata(path).map_err(|_| bad())?;
    if meta.file_type().is_symlink() || is_reparse_point(&meta) || !meta.is_dir() {
        return Err(bad());
    }
    let canonical = fs::canonicalize(path)
        .ok()
        .and_then(|p| local_docs::plain_path(&p))
        .map(PathBuf::from)
        .ok_or_else(bad)?;
    if canonical.parent().is_none() {
        return Err(ROOT_MSG.to_string());
    }
    if let Some(home) = home {
        let same = |a: &Path| fs::canonicalize(a).ok();
        if same(home).is_some() && same(home) == same(&canonical) {
            return Err(ROOT_MSG.to_string());
        }
    }
    Ok(canonical)
}

/// Every file the Files screen can show, with the folders that hold them.
/// Hidden entries and links are left out.
pub fn list(root: &Path) -> Result<(Vec<DocNode>, bool), String> {
    let scan = local_docs::scan_folder_by(root, local_docs::Limits::DEFAULT, listable)
        .map_err(|_| BAD_FOLDER_MSG.to_string())?;
    Ok((scan.nodes, scan.truncated))
}

fn max_bytes(view: View) -> u64 {
    match view {
        View::Pdf | View::Office | View::Image => PDF_MAX_BYTES,
        _ => TEXT_MAX_BYTES,
    }
}

fn listable(path: &Path, name: &str) -> bool {
    let Some(kind) = kinds::of(name) else {
        return false;
    };
    fs::metadata(path).is_ok_and(|m| m.len() <= max_bytes(kind.view))
}

/// `rel` as plain relative names only: no `..`, no root, nothing hidden.
fn plain_rel(rel: &str) -> Result<&Path, String> {
    let path = Path::new(rel);
    let plain = !rel.is_empty()
        && !rel.contains('\\')
        && !rel.contains('\0')
        && path.components().all(|c| match c {
            Component::Normal(seg) => !seg.to_string_lossy().starts_with('.'),
            _ => false,
        });
    if plain {
        Ok(path)
    } else {
        Err(OUTSIDE_MSG.to_string())
    }
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// An existing file inside `root`, after resolving links.
pub fn resolve(root: &Path, rel: &str) -> Result<(PathBuf, &'static kinds::Kind), String> {
    plain_rel(rel)?;
    let kind = kinds::of(file_name(rel)).ok_or_else(|| OUTSIDE_MSG.to_string())?;
    let root = fs::canonicalize(root).map_err(|_| BAD_FOLDER_MSG.to_string())?;
    let full = fs::canonicalize(root.join(rel)).map_err(|_| GONE_MSG.to_string())?;
    if !full.starts_with(&root) || !full.is_file() {
        return Err(OUTSIDE_MSG.to_string());
    }
    // A link inside the folder may point at a hidden file or another type.
    let inner = full
        .strip_prefix(&root)
        .map_err(|_| OUTSIDE_MSG.to_string())?;
    let hidden = inner
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
    if hidden || kinds::of(&full.to_string_lossy()).map(|k| k.view) != Some(kind.view) {
        return Err(OUTSIDE_MSG.to_string());
    }
    Ok((full, kind))
}

/// Where a new file would go: its folder must already exist inside `root`.
fn resolve_new(root: &Path, rel: &str) -> Result<PathBuf, String> {
    plain_rel(rel)?;
    let kind = kinds::of(file_name(rel)).ok_or_else(|| NOT_CREATABLE_MSG.to_string())?;
    if !kind.create {
        return Err(NOT_CREATABLE_MSG.to_string());
    }
    new_path(root, rel)
}

/// The checked place for a file that doesn't exist yet.
fn new_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    plain_rel(rel)?;
    let root = fs::canonicalize(root).map_err(|_| BAD_FOLDER_MSG.to_string())?;
    let target = root.join(rel);
    let parent = target.parent().ok_or_else(|| OUTSIDE_MSG.to_string())?;
    let parent = fs::canonicalize(parent).map_err(|_| "That folder doesn't exist.".to_string())?;
    if !parent.starts_with(&root) || !parent.is_dir() {
        return Err(OUTSIDE_MSG.to_string());
    }
    let name = target.file_name().ok_or_else(|| OUTSIDE_MSG.to_string())?;
    let target = parent.join(name);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(EXISTS_MSG.to_string());
    }
    Ok(target)
}

fn read_capped(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    fs::File::open(path)
        .map_err(|_| GONE_MSG.to_string())?
        .take(max + 1)
        .read_to_end(&mut buf)
        .map_err(|_| GONE_MSG.to_string())?;
    if buf.len() as u64 > max {
        return Err(TOO_BIG_MSG.to_string());
    }
    Ok(buf)
}

/// Identifies one version of a file's bytes.
pub fn fingerprint(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    Lf,
    CrLf,
    Mixed,
}

fn line_ending(text: &str) -> Ending {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let lone_cr = text.matches('\r').count() > crlf;
    match (crlf, lf) {
        _ if lone_cr => Ending::Mixed,
        (0, _) => Ending::Lf,
        (_, 0) => Ending::CrLf,
        _ => Ending::Mixed,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFile {
    /// With `\n` line endings, whatever the file uses.
    pub content: String,
    pub fingerprint: String,
    /// Why it can't be edited, when it can't.
    pub read_only: Option<String>,
}

fn decode(bytes: &[u8], editable: bool) -> TextFile {
    let fingerprint = fingerprint(bytes);
    let (text, mut read_only) = match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), None),
        Err(_) => (
            String::from_utf8_lossy(bytes).into_owned(),
            Some("This file isn't UTF-8, so it opens read-only.".to_string()),
        ),
    };
    if line_ending(&text) == Ending::Mixed {
        read_only.get_or_insert_with(|| {
            "This file mixes line endings, so it opens read-only.".to_string()
        });
    }
    if !editable {
        read_only.get_or_insert_with(|| READ_ONLY_MSG.to_string());
    }
    TextFile {
        content: text.replace("\r\n", "\n"),
        fingerprint,
        read_only,
    }
}

pub fn read_text(root: &Path, rel: &str) -> Result<TextFile, String> {
    let (path, kind) = resolve(root, rel)?;
    if matches!(kind.view, View::Pdf | View::Office | View::Image) {
        return Err("That file has no text to read or change.".to_string());
    }
    let bytes = read_capped(&path, TEXT_MAX_BYTES)?;
    Ok(decode(&bytes, kind.edit))
}

pub fn read_pdf(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let (path, kind) = resolve(root, rel)?;
    if kind.view != View::Pdf {
        return Err(OUTSIDE_MSG.to_string());
    }
    read_capped(&path, PDF_MAX_BYTES)
}

/// The first `max` bytes of a file as text; empty when it can't be read.
pub fn read_start(path: &Path, max: u64) -> String {
    let mut buf = Vec::new();
    if let Ok(file) = fs::File::open(path) {
        let _ = file.take(max).read_to_end(&mut buf);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// The bytes of any file the screen knows, checked to be inside the folder.
pub fn read_bytes(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    let (path, _) = resolve(root, rel)?;
    read_capped(&path, PDF_MAX_BYTES)
}

/// Where a built or made file goes, whether or not it is there yet.
pub fn check_result_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    plain_rel(rel)?;
    if fs::symlink_metadata(root.join(rel)).is_ok() {
        // Refuses a link that leads outside.
        return Ok(resolve(root, rel)?.0);
    }
    kinds::of(file_name(rel)).ok_or_else(|| NOT_CREATABLE_MSG.to_string())?;
    new_path(root, rel)
}

/// The fingerprint of the file at `rel`, or `None` when there is none.
pub fn result_fingerprint(root: &Path, rel: &str) -> Result<Option<String>, String> {
    plain_rel(rel)?;
    if fs::symlink_metadata(root.join(rel)).is_err() {
        return Ok(None);
    }
    Ok(Some(fingerprint(&read_bytes(root, rel)?)))
}

/// Writes a built or made file, over one that is there. Returns its fingerprint.
pub fn write_result(root: &Path, rel: &str, bytes: &[u8]) -> Result<String, String> {
    let path = check_result_path(root, rel)?;
    replace_file(&path, bytes)?;
    Ok(fingerprint(bytes))
}

/// Removes a made file, only if nothing has changed it since.
pub fn remove_result(root: &Path, rel: &str, expected: &str) -> Result<(), String> {
    let (path, _) = resolve(root, rel)?;
    if fingerprint(&read_capped(&path, PDF_MAX_BYTES)?) != expected {
        return Err(CHANGED_MSG.to_string());
    }
    fs::remove_file(path).map_err(|_| WRITE_MSG.to_string())
}

/// The fingerprint on disk now, to notice changes made elsewhere.
pub fn current_fingerprint(root: &Path, rel: &str) -> Result<String, String> {
    let (path, kind) = resolve(root, rel)?;
    Ok(fingerprint(&read_capped(&path, max_bytes(kind.view))?))
}

/// Writes a temporary file beside `path`, then renames it over `path`, so a
/// crash never leaves half a file.
fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let write_err = |_| WRITE_MSG.to_string();
    let dir = path.parent().ok_or_else(|| WRITE_MSG.to_string())?;
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|_| WRITE_MSG.to_string())?;
    // Hidden, so a leftover one never shows in the file list.
    let temp = dir.join(format!(".astryn-{:016x}.tmp", u64::from_le_bytes(random)));
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(write_err)?;
        file.write_all(bytes).map_err(write_err)?;
        file.sync_all().map_err(write_err)?;
        if let Ok(meta) = fs::metadata(path) {
            fs::set_permissions(&temp, meta.permissions()).map_err(write_err)?;
        }
        fs::rename(&temp, path).map_err(write_err)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

/// Saves `content` (with `\n` line endings) over the version `expected`, keeping
/// the file's line endings. Returns the new fingerprint.
pub fn save_text(root: &Path, rel: &str, content: &str, expected: &str) -> Result<String, String> {
    let (path, kind) = resolve(root, rel)?;
    if !kind.edit {
        return Err(READ_ONLY_MSG.to_string());
    }
    let old = read_capped(&path, TEXT_MAX_BYTES)?;
    if fingerprint(&old) != expected {
        return Err(CHANGED_MSG.to_string());
    }
    let old = String::from_utf8(old).map_err(|_| READ_ONLY_MSG.to_string())?;
    let content = content.replace("\r\n", "\n");
    let text = match line_ending(&old) {
        Ending::Mixed => return Err(READ_ONLY_MSG.to_string()),
        Ending::CrLf => content.replace('\n', "\r\n"),
        Ending::Lf => content,
    };
    if text.len() as u64 > TEXT_MAX_BYTES {
        return Err(TOO_BIG_MSG.to_string());
    }
    replace_file(&path, text.as_bytes())?;
    Ok(fingerprint(text.as_bytes()))
}

/// Makes a new text file and never replaces one. Returns its fingerprint.
pub fn create_text(root: &Path, rel: &str, content: &str) -> Result<String, String> {
    let path = resolve_new(root, rel)?;
    if content.len() as u64 > TEXT_MAX_BYTES {
        return Err(TOO_BIG_MSG.to_string());
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => EXISTS_MSG.to_string(),
            _ => WRITE_MSG.to_string(),
        })?;
    file.write_all(content.as_bytes())
        .map_err(|_| WRITE_MSG.to_string())?;
    Ok(fingerprint(content.as_bytes()))
}

/// Removes a file this app created, only if nothing has changed it since.
pub fn remove_unchanged(root: &Path, rel: &str, expected: &str) -> Result<(), String> {
    let (path, _) = resolve(root, rel)?;
    if fingerprint(&read_capped(&path, TEXT_MAX_BYTES)?) != expected {
        return Err(CHANGED_MSG.to_string());
    }
    fs::remove_file(path).map_err(|_| WRITE_MSG.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.md"), "# Hi\n").unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/b.tex"), "x").unwrap();
        fs::write(dir.path().join(".env"), "SECRET=1").unwrap();
        dir
    }

    #[test]
    fn paths_cannot_leave_the_folder() {
        let dir = folder();
        let outer = tempfile::tempdir().unwrap();
        fs::write(outer.path().join("secret.md"), "secret").unwrap();
        let root = dir.path();

        for bad in [
            "../secret.md",
            "sub/../../secret.md",
            "/etc/passwd",
            ".env",
            "sub\\b.tex",
            "",
        ] {
            assert!(read_text(root, bad).is_err(), "{bad}");
            assert!(create_text(root, bad, "x").is_err(), "create {bad}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(outer.path().join("secret.md"), root.join("link.md")).unwrap();
            symlink(outer.path(), root.join("out")).unwrap();
            symlink(root.join(".env"), root.join("env.txt")).unwrap();
            assert!(read_text(root, "link.md").is_err());
            assert!(read_text(root, "out/secret.md").is_err());
            assert!(read_text(root, "env.txt").is_err());
            assert!(create_text(root, "out/new.md", "x").is_err());
            assert!(!outer.path().join("new.md").exists());
            let (nodes, _) = list(root).unwrap();
            let names: Vec<&str> = nodes.iter().map(|n| n.path.as_str()).collect();
            assert_eq!(names, ["a.md", "sub", "sub/b.tex"]);
        }
    }

    #[test]
    fn a_file_changed_elsewhere_is_never_overwritten() {
        let dir = folder();
        let read = read_text(dir.path(), "a.md").unwrap();
        fs::write(dir.path().join("a.md"), "changed by another program").unwrap();

        assert_eq!(
            save_text(dir.path(), "a.md", "mine", &read.fingerprint),
            Err(CHANGED_MSG.to_string())
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("a.md")).unwrap(),
            "changed by another program"
        );
    }

    #[test]
    fn line_endings_are_kept_and_bangla_survives() {
        let dir = folder();
        let path = dir.path().join("bn.txt");
        fs::write(&path, "আমার নাম\r\nদুই\r\n").unwrap();
        let read = read_text(dir.path(), "bn.txt").unwrap();
        assert_eq!(read.content, "আমার নাম\nদুই\n");
        assert_eq!(read.read_only, None);

        let saved = save_text(dir.path(), "bn.txt", "আমার নাম\nতিন\n", &read.fingerprint).unwrap();

        assert_eq!(fs::read(&path).unwrap(), "আমার নাম\r\nতিন\r\n".as_bytes());
        assert_eq!(saved, current_fingerprint(dir.path(), "bn.txt").unwrap());
    }

    #[test]
    fn odd_files_open_read_only() {
        let dir = folder();
        fs::write(dir.path().join("latin.txt"), [0x63, 0xe9]).unwrap();
        fs::write(dir.path().join("mixed.txt"), "a\r\nb\n").unwrap();
        for name in ["latin.txt", "mixed.txt"] {
            let read = read_text(dir.path(), name).unwrap();
            assert!(read.read_only.is_some(), "{name}");
            assert!(save_text(dir.path(), name, "z", &read.fingerprint).is_err());
        }
    }

    #[test]
    fn create_refuses_an_existing_name_and_remove_checks_the_version() {
        let dir = folder();
        assert_eq!(
            create_text(dir.path(), "a.md", "x"),
            Err(EXISTS_MSG.to_string())
        );
        assert_eq!(
            create_text(dir.path(), "new.pdf", "x"),
            Err(NOT_CREATABLE_MSG.to_string())
        );
        let made = create_text(dir.path(), "sub/new.md", "one").unwrap();
        fs::write(dir.path().join("sub/new.md"), "two").unwrap();
        assert_eq!(
            remove_unchanged(dir.path(), "sub/new.md", &made),
            Err(CHANGED_MSG.to_string())
        );
        assert!(dir.path().join("sub/new.md").exists());
    }

    #[test]
    fn home_and_drive_roots_are_refused() {
        let dir = folder();
        assert_eq!(
            check_root_with_home(dir.path(), Some(dir.path())),
            Err(ROOT_MSG.to_string())
        );
        assert!(check_root_with_home(dir.path(), None).is_ok());
        assert!(check_root_with_home(Path::new("relative"), None).is_err());
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        assert_eq!(
            check_root_with_home(Path::new(root), None),
            Err(ROOT_MSG.to_string())
        );
    }
}
