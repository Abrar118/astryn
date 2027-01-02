//! The container jobs: Word files, slides, diagrams and scripts. Each gets a
//! temporary folder with copies of what it needs, and only the results it names
//! are copied back.

use std::fs;
use std::path::{Path, PathBuf};

use sqlx::SqlitePool;

use super::{container, folder, results};

pub const EDITED_MSG: &str =
    "That file was changed since Astryn made it, or Astryn didn't make it, so it won't be replaced. Use another name.";
const NO_RESULT_MSG: &str = "The job finished but didn't make that file.";
const MAX_IMAGES: usize = 40;

/// Where a job's results go.
pub struct Target<'a> {
    pub pool: &'a SqlitePool,
    pub folder_id: i64,
    pub root: &'a Path,
}

fn ending(path: &str) -> String {
    path.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn need(path: &str, endings: &[&str]) -> Result<(), String> {
    if endings.contains(&ending(path).as_str()) {
        Ok(())
    } else {
        Err(format!("The name must end in .{}.", endings.join(" or .")))
    }
}

/// The folder part of a path inside the folder, with its slash.
fn dir_of(rel: &str) -> &str {
    rel.rfind('/').map_or("", |at| &rel[..=at])
}

fn name_of(rel: &str) -> &str {
    &rel[dir_of(rel).len()..]
}

/// Copies the pictures a document or slide script may use, from its own folder.
fn copy_images(root: &Path, near: &str, job: &Path) -> Result<(), String> {
    let dir = dir_of(near);
    let (nodes, _) = folder::list(root)?;
    let images = nodes
        .iter()
        .filter(|n| n.kind == "blob" && n.path.starts_with(dir))
        .filter(|n| matches!(ending(&n.path).as_str(), "png" | "jpg" | "jpeg" | "svg"))
        .take(MAX_IMAGES);
    for image in images {
        let to = job.join(&image.path[dir.len()..]);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|_| NO_RESULT_MSG.to_string())?;
        }
        fs::write(to, folder::read_bytes(root, &image.path)?)
            .map_err(|_| NO_RESULT_MSG.to_string())?;
    }
    Ok(())
}

async fn job(dir: &Path, argv: Vec<String>) -> Result<String, String> {
    let dir = dir.to_path_buf();
    let (ok, output) = tauri::async_runtime::spawn_blocking(move || {
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        container::run_job(&dir, &argv)
    })
    .await
    .map_err(|_| "Internal error.".to_string())??;
    if ok {
        Ok(output)
    } else {
        Err(format!("The job failed:\n{output}"))
    }
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| p.to_string()).collect()
}

/// A result from the job folder. Links and missing files don't count.
fn result_bytes(job: &Path, name: &str) -> Result<Vec<u8>, String> {
    let path = job.join(name);
    let meta = fs::symlink_metadata(&path).map_err(|_| NO_RESULT_MSG.to_string())?;
    if !meta.is_file() || meta.len() > folder::PDF_MAX_BYTES {
        return Err(NO_RESULT_MSG.to_string());
    }
    fs::read(path).map_err(|_| NO_RESULT_MSG.to_string())
}

/// Checks before the work that `output` may be written.
async fn check_output(to: &Target<'_>, output: &str, endings: &[&str]) -> Result<(), String> {
    need(output, endings)?;
    if !results::replaceable(to.pool, to.folder_id, to.root, output).await? {
        return Err(EDITED_MSG.to_string());
    }
    Ok(())
}

fn write_job_file(job: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    fs::write(job.join(name), bytes).map_err(|_| NO_RESULT_MSG.to_string())
}

/// Markdown to Word or PDF.
pub async fn make_document(
    to: &Target<'_>,
    source: &str,
    output: &str,
    now: &str,
) -> Result<(), String> {
    need(source, &["md", "markdown"])?;
    check_output(to, output, &["docx", "pdf"]).await?;
    let text = folder::read_text(to.root, source)?.content;
    let dir = container::TempDir::new("astryn-job")?;
    copy_images(to.root, source, dir.path())?;
    write_job_file(dir.path(), "in.md", text.as_bytes())?;
    job(dir.path(), argv(&["pandoc", "in.md", "-o", "out.docx"])).await?;
    if ending(output) == "pdf" {
        job(dir.path(), to_pdf("out.docx")).await?;
    }
    let made = result_bytes(dir.path(), &format!("out.{}", ending(output)))?;
    results::write(to.pool, to.folder_id, to.root, output, &made, None, now).await
}

fn to_pdf(name: &str) -> Vec<String> {
    argv(&[
        "soffice",
        "--headless",
        "--convert-to",
        "pdf",
        "--outdir",
        "/work",
        name,
    ])
}

/// A Word file or slide deck as a PDF, to look at. Nothing is written to the
/// folder.
pub async fn preview(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    need(rel, &["docx", "pptx"])?;
    let bytes = folder::read_bytes(root, rel)?;
    let dir = container::TempDir::new("astryn-job")?;
    let name = format!("in.{}", ending(rel));
    write_job_file(dir.path(), &name, &bytes)?;
    job(dir.path(), to_pdf(&name)).await?;
    result_bytes(dir.path(), "in.pdf")
}

/// Runs a slide script that uses `astryn_slides`, which must save `output`'s
/// file name.
pub async fn make_slides(
    to: &Target<'_>,
    output: &str,
    script: &str,
    now: &str,
) -> Result<(), String> {
    check_output(to, output, &["pptx"]).await?;
    let dir = container::TempDir::new("astryn-job")?;
    copy_images(to.root, output, dir.path())?;
    write_job_file(dir.path(), "slides_script.py", script.as_bytes())?;
    job(dir.path(), argv(&["python", "slides_script.py"])).await?;
    let made = result_bytes(dir.path(), name_of(output)).map_err(|_| {
        format!(
            "The script didn't save {}. End it with deck.save(\"{}\").",
            name_of(output),
            name_of(output)
        )
    })?;
    results::write(
        to.pool,
        to.folder_id,
        to.root,
        output,
        &made,
        Some(script),
        now,
    )
    .await
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Diagram {
    Mermaid,
    D2,
}

/// A diagram as SVG or PNG. `svg` is the window's drawing of Mermaid code.
pub async fn render_diagram(
    to: &Target<'_>,
    language: Diagram,
    code: &str,
    svg: Option<String>,
    output: &str,
    now: &str,
) -> Result<(), String> {
    check_output(to, output, &["svg", "png"]).await?;
    let png = ending(output) == "png";
    let made = match (language, svg) {
        (Diagram::Mermaid, Some(svg)) if !png => svg.into_bytes(),
        (language, svg) => {
            let dir = container::TempDir::new("astryn-job")?;
            match (language, svg) {
                (Diagram::Mermaid, Some(svg)) => {
                    write_job_file(dir.path(), "out.svg", svg.as_bytes())?
                }
                (Diagram::D2, _) => {
                    write_job_file(dir.path(), "in.d2", code.as_bytes())?;
                    job(dir.path(), argv(&["d2", "in.d2", "out.svg"])).await?;
                }
                (Diagram::Mermaid, None) => return Err(NO_RESULT_MSG.to_string()),
            }
            if png {
                job(
                    dir.path(),
                    argv(&["rsvg-convert", "--zoom", "2", "-o", "out.png", "out.svg"]),
                )
                .await?;
            }
            result_bytes(dir.path(), &format!("out.{}", ending(output)))?
        }
    };
    results::write(to.pool, to.folder_id, to.root, output, &made, None, now).await
}

/// Runs a Python script over copies of `inputs`, and copies back only the files
/// named in `outputs`. Returns what it printed.
pub async fn run_code(
    to: &Target<'_>,
    script: &str,
    inputs: &[String],
    outputs: &[String],
    now: &str,
) -> Result<String, String> {
    if inputs.len() > MAX_IMAGES || outputs.len() > MAX_IMAGES {
        return Err("Name at most 40 files.".to_string());
    }
    for output in outputs {
        folder::check_result_path(to.root, output)?;
        if !results::replaceable(to.pool, to.folder_id, to.root, output).await?
            && !inputs.contains(output)
        {
            return Err(EDITED_MSG.to_string());
        }
    }
    let dir = container::TempDir::new("astryn-job")?;
    for input in inputs {
        let bytes = folder::read_bytes(to.root, input)?;
        let copy: PathBuf = dir.path().join(input);
        if let Some(parent) = copy.parent() {
            fs::create_dir_all(parent).map_err(|_| NO_RESULT_MSG.to_string())?;
        }
        fs::write(copy, bytes).map_err(|_| NO_RESULT_MSG.to_string())?;
    }
    write_job_file(dir.path(), "job_script.py", script.as_bytes())?;
    let mut printed = job(dir.path(), argv(&["python", "job_script.py"])).await?;
    for output in outputs {
        match result_bytes(dir.path(), output) {
            Ok(made) => {
                results::write(to.pool, to.folder_id, to.root, output, &made, None, now).await?;
                printed.push_str(&format!("\nSaved {output}."));
            }
            Err(_) => printed.push_str(&format!("\nThe script didn't make {output}.")),
        }
    }
    Ok(printed)
}

/// These need Docker and the built tools image: `cargo test -- --ignored jobs`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_state;
    use crate::files::store;

    const NOW: &str = "2027-01-02T10:00:00Z";

    #[tokio::test]
    #[ignore]
    async fn real_jobs_make_files_and_only_named_results_come_back() {
        let (_db, state) = test_state(&[]).await;
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        fs::write(root.join("a.md"), "# Title\n\nবাংলা\n").unwrap();
        let folder = store::add_folder(&state.pool, root.to_str().unwrap(), NOW)
            .await
            .unwrap();
        let to = Target {
            pool: &state.pool,
            folder_id: folder.id,
            root: &root,
        };

        make_document(&to, "a.md", "a.docx", NOW).await.unwrap();
        assert!(fs::read(root.join("a.docx")).unwrap().starts_with(b"PK"));

        let script = "import astryn_slides as s\nd = s.Deck()\nd.bullets('Why', ['Fast']).animate('body', 'fly')\nd.save('talk.pptx')\n";
        make_slides(&to, "talk.pptx", script, NOW).await.unwrap();
        let read = "from pptx import Presentation\nfor s in Presentation('talk.pptx').slides:\n    for h in s.shapes:\n        print(h.text_frame.text)\n";
        let printed = run_code(&to, read, &["talk.pptx".into()], &[], NOW)
            .await
            .unwrap();
        assert_eq!(printed, "Why\nFast\n");

        render_diagram(&to, Diagram::D2, "a -> b\n", None, "d.svg", NOW)
            .await
            .unwrap();
        assert!(root.join("d.svg").exists());

        let script = "open('kept.txt', 'w').write('yes')\nopen('other.txt', 'w').write('no')\n\
                      import urllib.request\n\
                      try:\n    urllib.request.urlopen('https://pypi.org', timeout=5)\n    print('online')\n\
                      except Exception:\n    print('no network')\n";
        let printed = run_code(&to, script, &[], &["kept.txt".into()], NOW)
            .await
            .unwrap();
        assert!(printed.contains("no network"), "{printed}");
        assert!(root.join("kept.txt").exists() && !root.join("other.txt").exists());

        let greedy = "x = bytearray(2 * 1024 ** 3)\nprint('not limited')\n";
        assert!(run_code(&to, greedy, &[], &[], NOW).await.is_err());
    }
}
