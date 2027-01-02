//! Building a .tex file with the LaTeX already on this computer. The build runs
//! in its own temporary folder and only the PDF is copied back.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;
use sqlx::SqlitePool;

use super::{folder, store};
use crate::child_job::ChildJob;

/// Mac apps don't get the terminal's search path, so these are looked in.
pub const TOOL_DIRS: [&str; 4] = [
    "/Library/TeX/texbin",
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/usr/bin",
];
const LIMIT: Duration = Duration::from_secs(2 * 60);
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ERROR_LINES: usize = 30;

pub const NO_LATEX_MSG: &str = "No LaTeX found. Install TeX Live or MacTeX, then try again.";
pub const NOT_TEX_MSG: &str = "Only a .tex file can be built.";
pub const TIMEOUT_MSG: &str = "The build took more than 2 minutes, so it was stopped.";
pub const SHELL_ESCAPE_MSG: &str =
    "This file needs LaTeX's shell escape, which Astryn never turns on, so it won't build.";
const BUILD_MSG: &str = "Couldn't run the LaTeX build.";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Outcome {
    /// `pdf` is the file's path inside the folder.
    Built {
        pdf: String,
    },
    /// A PDF Astryn didn't make is in the way.
    NeedsConfirm {
        pdf: String,
    },
    Failed {
        errors: String,
    },
}

struct Tool {
    path: PathBuf,
    latexmk: bool,
}

fn find_in(dirs: &[&Path]) -> Option<Tool> {
    for (name, latexmk) in [("latexmk", true), ("pdflatex", false)] {
        for dir in dirs {
            let path = dir.join(name);
            if path.is_file() {
                return Some(Tool { path, latexmk });
            }
        }
    }
    None
}

/// A folder under the system temp folder, removed when dropped.
struct BuildDir(PathBuf);

impl BuildDir {
    fn new() -> Result<Self, String> {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|_| BUILD_MSG.to_string())?;
        let path =
            std::env::temp_dir().join(format!("astryn-latex-{:016x}", u64::from_le_bytes(random)));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path).map_err(|_| BUILD_MSG.to_string())?;
        Ok(Self(path))
    }
}

impl Drop for BuildDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn command(tool: &Tool, source: &Path, out: &Path) -> Result<Command, String> {
    let cwd = source.parent().ok_or_else(|| BUILD_MSG.to_string())?;
    let name = source.file_name().ok_or_else(|| BUILD_MSG.to_string())?;
    let mut out_arg = std::ffi::OsString::from(if tool.latexmk {
        "-outdir="
    } else {
        "-output-directory="
    });
    out_arg.push(out);
    let mut cmd = Command::new(&tool.path);
    if tool.latexmk {
        // -norc: a latexmkrc in the project could run any command.
        cmd.args(["-norc", "-pdf"]);
    }
    cmd.args([
        "-no-shell-escape",
        "-interaction=nonstopmode",
        "-halt-on-error",
    ])
    .arg(out_arg)
    // `./` so that a file name can never be read as an option.
    .arg(Path::new(".").join(name))
    .current_dir(cwd)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .env_clear();
    // latexmk runs pdflatex by name.
    let bin = tool.path.parent().unwrap_or(Path::new("/usr/bin"));
    let mut path = bin.as_os_str().to_os_string();
    path.push(":/usr/bin:/bin");
    cmd.env("PATH", path);
    for key in ["HOME", "LANG", "LC_ALL"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    // TeX may only open files in the project folder, its own trees and the
    // build folder, so a file can't pull in anything else from the computer.
    cmd.env("openin_any", "p").env("TEXMFOUTPUT", out);
    Ok(cmd)
}

/// The log's error lines, each with the lines that say where it happened.
fn error_lines(log: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut following = 0;
    for line in log.lines() {
        if line.starts_with('!') {
            following = 4;
        } else if following == 0 {
            continue;
        } else {
            following -= 1;
        }
        if !line.trim().is_empty() {
            out.push(line);
        }
        if out.len() >= MAX_ERROR_LINES {
            break;
        }
    }
    if out.is_empty() {
        return "The build failed without naming an error.".to_string();
    }
    out.join("\n")
}

fn needs_shell_escape(log: &str) -> bool {
    let log = log.to_ascii_lowercase();
    [
        "you must invoke latex with the -shell-escape flag",
        "-shell-escape (or --enable-write18)",
        "shell escape feature is not enabled",
        "package minted error: you must",
    ]
    .iter()
    .any(|s| log.contains(s))
}

/// Runs the build and returns the PDF's bytes, or the error lines.
fn run(tool: &Tool, source: &Path, limit: Duration) -> Result<Result<Vec<u8>, String>, String> {
    let out = BuildDir::new()?;
    let cmd = command(tool, source, &out.0)?;
    let mut child = ChildJob::spawn(cmd).map_err(|_| BUILD_MSG.to_string())?;
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| BUILD_MSG.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            child.terminate_and_wait(Duration::from_secs(5));
            return Err(TIMEOUT_MSG.to_string());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let stem = source.file_stem().ok_or_else(|| BUILD_MSG.to_string())?;
    let mut pdf = out.0.join(stem).into_os_string();
    let mut log = pdf.clone();
    pdf.push(".pdf");
    log.push(".log");
    if status.success() {
        if let Ok(meta) = fs::metadata(&pdf) {
            if meta.len() > folder::PDF_MAX_BYTES {
                return Err("The PDF is too big to open here.".to_string());
            }
            return fs::read(&pdf).map(Ok).map_err(|_| BUILD_MSG.to_string());
        }
    }
    let log = folder::read_start(Path::new(&log), MAX_LOG_BYTES);
    if needs_shell_escape(&log) {
        return Err(SHELL_ESCAPE_MSG.to_string());
    }
    Ok(Err(error_lines(&log)))
}

/// The PDF's path inside the folder, beside the source.
fn pdf_path(rel: &str) -> Result<String, String> {
    let (stem, ending) = rel
        .rsplit_once('.')
        .ok_or_else(|| NOT_TEX_MSG.to_string())?;
    if !ending.eq_ignore_ascii_case("tex") {
        return Err(NOT_TEX_MSG.to_string());
    }
    Ok(format!("{stem}.pdf"))
}

/// Builds `rel` with the tool found in `dirs`. A PDF that Astryn didn't make,
/// or that changed since, is replaced only when `replace` is set.
pub async fn build_in(
    dirs: &[&Path],
    pool: &SqlitePool,
    folder_id: i64,
    root: &Path,
    rel: &str,
    replace: bool,
) -> Result<Outcome, String> {
    let pdf = pdf_path(rel)?;
    let (source, _) = folder::resolve(root, rel)?;
    let tool = find_in(dirs).ok_or_else(|| NO_LATEX_MSG.to_string())?;
    let ours = store::made_fingerprint(pool, folder_id, &pdf).await?;
    let on_disk = folder::result_fingerprint(root, &pdf)?;
    if !replace && on_disk.is_some() && on_disk != ours {
        return Ok(Outcome::NeedsConfirm { pdf });
    }
    let built = tauri::async_runtime::spawn_blocking(move || run(&tool, &source, LIMIT))
        .await
        .map_err(|_| BUILD_MSG.to_string())??;
    let bytes = match built {
        Ok(bytes) => bytes,
        Err(errors) => return Ok(Outcome::Failed { errors }),
    };
    // It may have changed while the build ran.
    if !replace && folder::result_fingerprint(root, &pdf)? != on_disk {
        return Ok(Outcome::NeedsConfirm { pdf });
    }
    let fingerprint = folder::write_result(root, &pdf, &bytes)?;
    store::set_made(pool, folder_id, &pdf, &fingerprint, None).await?;
    Ok(Outcome::Built { pdf })
}

pub async fn build(
    pool: &SqlitePool,
    folder_id: i64,
    root: &Path,
    rel: &str,
    replace: bool,
) -> Result<Outcome, String> {
    let dirs = TOOL_DIRS.map(Path::new);
    build_in(&dirs, pool, folder_id, root, rel, replace).await
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::commands::test_state;

    const HELLO: &str = "\\documentclass{article}\\begin{document}Hello\\end{document}\n";

    fn installed() -> bool {
        find_in(&TOOL_DIRS.map(Path::new)).is_some()
    }

    async fn setup(tex: &str) -> (tempfile::TempDir, SqlitePool, i64, tempfile::TempDir) {
        let (db, state) = test_state(&[]).await;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.tex"), tex).unwrap();
        let row = store::add_folder(
            &state.pool,
            dir.path().to_str().unwrap(),
            "2027-01-02T10:00:00Z",
        )
        .await
        .unwrap();
        (dir, state.pool, row.id, db)
    }

    /// A stand-in for latexmk: a shell script, so timing and cleanup can be
    /// tested without LaTeX.
    fn fake_tool(body: &str) -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let path = bin.path().join("latexmk");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[test]
    fn a_build_is_stopped_at_the_limit_and_its_folder_removed() {
        let (dir, bin) = (
            tempfile::tempdir().unwrap(),
            fake_tool("echo \"$@\" > args; sleep 30"),
        );
        let source = dir.path().join("a.tex");
        fs::write(&source, HELLO).unwrap();
        let tool = find_in(&[bin.path()]).unwrap();
        let started = Instant::now();
        let err = run(&tool, &source, Duration::from_millis(500)).unwrap_err();
        assert_eq!(err, TIMEOUT_MSG);
        assert!(started.elapsed() < Duration::from_secs(20));
        let args = fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(args.starts_with("-norc -pdf -no-shell-escape"));
        let out = args
            .split_whitespace()
            .find_map(|a| a.strip_prefix("-outdir="))
            .unwrap();
        assert!(!Path::new(out).exists());
    }

    #[test]
    fn only_error_lines_are_kept() {
        let log =
            "This is TeX\n! Undefined control sequence.\nl.3 \\nope\n\nmore\nnoise\nnoise\nnoise\n";
        let kept = error_lines(log);
        assert!(kept.starts_with("! Undefined control sequence.\nl.3 \\nope"));
        assert!(kept.lines().count() <= 5);
        assert!(needs_shell_escape(
            "Package minted Error: You must invoke LaTeX with the -shell-escape flag."
        ));
    }

    #[tokio::test]
    async fn a_pdf_astryn_did_not_make_needs_a_yes() {
        if !installed() {
            eprintln!("skipped: no LaTeX here");
            return;
        }
        let (dir, pool, id, _db) = setup(HELLO).await;
        fs::write(dir.path().join("a.pdf"), b"mine").unwrap();
        let first = build(&pool, id, dir.path(), "a.tex", false).await.unwrap();
        assert_eq!(
            first,
            Outcome::NeedsConfirm {
                pdf: "a.pdf".into()
            }
        );
        assert_eq!(fs::read(dir.path().join("a.pdf")).unwrap(), b"mine");
        let built = Outcome::Built {
            pdf: "a.pdf".into(),
        };
        assert_eq!(
            build(&pool, id, dir.path(), "a.tex", true).await.unwrap(),
            built
        );
        // Astryn's own PDF is replaced without asking.
        assert_eq!(
            build(&pool, id, dir.path(), "a.tex", false).await.unwrap(),
            built
        );
        assert!(fs::read(dir.path().join("a.pdf"))
            .unwrap()
            .starts_with(b"%PDF"));
        let mut names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["a.pdf", "a.tex"]);
    }

    #[tokio::test]
    async fn a_file_cannot_run_commands_or_read_outside_its_folder() {
        if !installed() {
            eprintln!("skipped: no LaTeX here");
            return;
        }
        let tex = "\\documentclass{article}\\begin{document}\
                   \\immediate\\write18{touch escaped}Hi\\end{document}\n";
        let (dir, pool, id, _db) = setup(tex).await;
        fs::write(dir.path().join("latexmkrc"), "system('touch from_rc');\n").unwrap();
        build(&pool, id, dir.path(), "a.tex", false).await.unwrap();
        assert!(!dir.path().join("escaped").exists());
        assert!(!dir.path().join("from_rc").exists());

        let secret = tempfile::tempdir().unwrap();
        fs::write(secret.path().join("secret.tex"), "SECRET").unwrap();
        let tex = format!(
            "\\documentclass{{article}}\\begin{{document}}\\input{{{}}}\\end{{document}}\n",
            secret.path().join("secret.tex").display()
        );
        fs::write(dir.path().join("b.tex"), tex).unwrap();
        let outcome = build(&pool, id, dir.path(), "b.tex", false).await.unwrap();
        assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
    }
}
