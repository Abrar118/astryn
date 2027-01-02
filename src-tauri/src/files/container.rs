//! Running tools in a locked-down container: no network, little memory, a
//! read-only system and one temporary folder. Docker is run with a list of
//! arguments, never through a shell.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use super::folder;
use crate::child_job::ChildJob;
use crate::db;

pub const IMAGE: &str = "astryn-tools";
const DOCKERFILE: &str = include_str!("../../../tools-image/Dockerfile");
const SLIDES_PY: &str = include_str!("../../../tools-image/astryn_slides.py");
const PACKAGES_KEY: &str = "files_container_packages";
const JOB_LIMIT: Duration = Duration::from_secs(2 * 60);
const BUILD_LIMIT: Duration = Duration::from_secs(30 * 60);
const MAX_OUTPUT_BYTES: u64 = 16 * 1024;
const MAX_PACKAGES: usize = 50;

pub const NO_DOCKER_MSG: &str = "Docker isn't installed. Install Docker or OrbStack to use this.";
pub const STOPPED_MSG: &str = "Docker isn't running. Start it, then try again.";
pub const NO_IMAGE_MSG: &str = "The tools image isn't built yet. Build it in Settings, under AI.";
pub const TIMEOUT_MSG: &str = "The job took more than 2 minutes, so it was stopped.";
pub const BAD_PACKAGE_MSG: &str = "Give one Python package name and an exact version.";
const RUN_MSG: &str = "Couldn't run Docker.";

pub(crate) fn find_docker() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = ["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin"]
        .iter()
        .map(PathBuf::from)
        .collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".orbstack/bin"));
        dirs.push(home.join(".docker/bin"));
    }
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
            dirs.push(root.join("Docker/Docker/resources/bin"));
        }
    }
    let name = if cfg!(windows) {
        "docker.exe"
    } else {
        "docker"
    };
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

pub(crate) fn docker_command(docker: &Path) -> Command {
    let mut cmd = Command::new(docker);
    cmd.env_clear().stdin(Stdio::null());
    // What the Docker client needs to find its server and config.
    for key in [
        "HOME",
        "PATH",
        "DOCKER_HOST",
        "DOCKER_CONTEXT",
        "DOCKER_CONFIG",
        "XDG_RUNTIME_DIR",
        "USERPROFILE",
        "SystemRoot",
        "ProgramData",
        "ProgramFiles",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}

/// A private temporary folder, removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(prefix: &str) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", random_hex()?));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path).map_err(|_| RUN_MSG.to_string())?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn random_hex() -> Result<String, String> {
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|_| RUN_MSG.to_string())?;
    Ok(format!("{:016x}", u64::from_le_bytes(random)))
}

/// Runs `cmd` to its end, keeping its output in a file beside the job. `None`
/// when it ran out of time.
pub(crate) fn run_limited(
    mut cmd: Command,
    limit: Duration,
) -> Result<Option<(bool, String)>, String> {
    let logs = TempDir::new("astryn-log")?;
    let log = logs.path().join("output");
    let file = fs::File::create(&log).map_err(|_| RUN_MSG.to_string())?;
    let errors = file.try_clone().map_err(|_| RUN_MSG.to_string())?;
    cmd.stdout(Stdio::from(file)).stderr(Stdio::from(errors));
    let mut child = ChildJob::spawn(cmd).map_err(|_| RUN_MSG.to_string())?;
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| RUN_MSG.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            child.terminate_and_wait(Duration::from_secs(5));
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let output = folder::read_start(&log, MAX_OUTPUT_BYTES);
    Ok(Some((status.success(), output)))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolsStatus {
    /// `missing`, `stopped` or `ready`.
    pub docker: &'static str,
    /// The tools image is built.
    pub image: bool,
}

fn check(docker: &Path, args: &[&str]) -> bool {
    let mut cmd = docker_command(docker);
    cmd.args(args);
    matches!(
        run_limited(cmd, Duration::from_secs(15)),
        Ok(Some((true, _)))
    )
}

/// Blocking.
pub fn status() -> ToolsStatus {
    let Some(docker) = find_docker() else {
        return ToolsStatus {
            docker: "missing",
            image: false,
        };
    };
    if !check(&docker, &["version", "--format", "{{.Server.Version}}"]) {
        return ToolsStatus {
            docker: "stopped",
            image: false,
        };
    }
    ToolsStatus {
        docker: "ready",
        image: check(&docker, &["image", "inspect", IMAGE]),
    }
}

/// Docker, ready to run jobs, or why it can't. Blocking.
fn ready() -> Result<PathBuf, String> {
    let status = status();
    match (status.docker, status.image) {
        ("missing", _) => Err(NO_DOCKER_MSG.to_string()),
        ("stopped", _) => Err(STOPPED_MSG.to_string()),
        (_, false) => Err(NO_IMAGE_MSG.to_string()),
        _ => find_docker().ok_or_else(|| NO_DOCKER_MSG.to_string()),
    }
}

/// The user id the job runs as: the owner's, so results can be read back, and
/// never root.
fn job_user(dir: &Path) -> Result<String, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = fs::metadata(dir).map_err(|_| RUN_MSG.to_string())?;
        if meta.uid() != 0 {
            return Ok(format!("{}:{}", meta.uid(), meta.gid()));
        }
        // The app runs as root: the job still doesn't, so open the folder to it.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o777))
            .map_err(|_| RUN_MSG.to_string())?;
    }
    let _ = dir;
    Ok("10001:10001".to_string())
}

/// The whole `docker run` line: every limit is here.
pub fn run_args(name: &str, dir: &Path, user: &str, argv: &[&str]) -> Vec<OsString> {
    let mut mount = OsString::from("type=bind,dst=/work,src=");
    mount.push(dir);
    let mut args: Vec<OsString> = [
        "run",
        "--rm",
        "--name",
        name,
        "--log-driver",
        "none",
        "--network",
        "none",
        "--memory",
        "1g",
        "--memory-swap",
        "1g",
        "--cpus",
        "2",
        "--pids-limit",
        "256",
        "--read-only",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges",
        "--user",
        user,
        "--tmpfs",
        "/tmp:rw,size=256m",
        "--env",
        "HOME=/tmp",
        "--workdir",
        "/work",
        "--pull",
        "never",
        "--mount",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(mount);
    args.push(IMAGE.into());
    args.extend(argv.iter().map(OsString::from));
    args
}

/// Runs `argv` in a container over the folder `dir`. Returns whether it
/// succeeded and what it printed. Blocking.
pub fn run_job(dir: &Path, argv: &[&str]) -> Result<(bool, String), String> {
    let docker = ready()?;
    let name = format!("astryn-job-{}", random_hex()?);
    let user = job_user(dir)?;
    let mut cmd = docker_command(&docker);
    cmd.args(run_args(&name, dir, &user, argv));
    match run_limited(cmd, JOB_LIMIT)? {
        Some(done) => Ok(done),
        None => {
            // Ending the client leaves the container running.
            let mut remove = docker_command(&docker);
            remove.args(["rm", "--force", &name]);
            let _ = run_limited(remove, Duration::from_secs(30));
            Err(TIMEOUT_MSG.to_string())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
}

/// A plain package name and an exact version, so nothing else can reach pip.
pub fn check_package(name: &str, version: &str) -> Result<Package, String> {
    let starts = |s: &str, ok: fn(char) -> bool| s.chars().next().is_some_and(ok);
    let name_ok = name.len() <= 64
        && starts(name, |c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    let version_ok = version.len() <= 32
        && starts(version, |c| c.is_ascii_digit())
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.');
    if !name_ok || !version_ok {
        return Err(BAD_PACKAGE_MSG.to_string());
    }
    Ok(Package {
        name: name.to_string(),
        version: version.to_string(),
    })
}

pub async fn packages(pool: &SqlitePool) -> Result<Vec<Package>, String> {
    let saved = db::load_setting(pool, PACKAGES_KEY)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    Ok(saved
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}

fn dockerfile(extra: &[Package]) -> String {
    let mut out = DOCKERFILE.to_string();
    if !extra.is_empty() {
        // Before the user is dropped, so pip can install.
        let lines: String = extra
            .iter()
            .filter(|p| check_package(&p.name, &p.version).is_ok())
            .map(|p| format!("RUN pip install --no-cache-dir {}=={}\n", p.name, p.version))
            .collect();
        out = out.replacen("USER 10001:10001", &format!("{lines}USER 10001:10001"), 1);
    }
    out
}

/// Builds the tools image with `extra` packages. Needs the internet. Blocking.
pub fn build_image(extra: &[Package]) -> Result<(), String> {
    let docker = find_docker().ok_or_else(|| NO_DOCKER_MSG.to_string())?;
    if status().docker != "ready" {
        return Err(STOPPED_MSG.to_string());
    }
    let context = TempDir::new("astryn-image")?;
    let write = |name: &str, text: &str| {
        fs::write(context.path().join(name), text).map_err(|_| RUN_MSG.to_string())
    };
    write("Dockerfile", &dockerfile(extra))?;
    write("astryn_slides.py", SLIDES_PY)?;
    let mut cmd = docker_command(&docker);
    cmd.args(["build", "--tag", IMAGE]).arg(context.path());
    match run_limited(cmd, BUILD_LIMIT)? {
        Some((true, _)) => Ok(()),
        Some((false, _)) => Err(
            "Building the tools image failed. Check the internet connection, then try again."
                .to_string(),
        ),
        None => Err("Building the tools image took too long.".to_string()),
    }
}

/// Adds a package and rebuilds. The list only changes if the build works.
pub async fn add_package(pool: &SqlitePool, name: &str, version: &str) -> Result<String, String> {
    let added = check_package(name, version)?;
    let mut all = packages(pool).await?;
    all.retain(|p| !p.name.eq_ignore_ascii_case(&added.name));
    all.push(added.clone());
    if all.len() > MAX_PACKAGES {
        return Err("The tools image has too many added packages.".to_string());
    }
    let build = all.clone();
    tauri::async_runtime::spawn_blocking(move || build_image(&build))
        .await
        .map_err(|_| "Internal error.".to_string())??;
    let text = serde_json::to_string(&all).map_err(|_| "Internal error.".to_string())?;
    db::save_setting(pool, PACKAGES_KEY, &text)
        .await
        .map_err(|_| "Internal error.".to_string())?;
    Ok(format!("Added {} {}.", added.name, added.version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_job_has_no_network_and_its_limits() {
        let args: Vec<String> = run_args("n", Path::new("/tmp/j"), "501:20", &["python", "a.py"])
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let line = args.join(" ");
        for limit in [
            "--rm",
            "--network none",
            "--memory 1g --memory-swap 1g",
            "--cpus 2",
            "--pids-limit 256",
            "--read-only",
            "--cap-drop ALL",
            "--security-opt no-new-privileges",
            "--user 501:20",
            "--mount type=bind,dst=/work,src=/tmp/j",
        ] {
            assert!(line.contains(limit), "{limit}: {line}");
        }
        assert!(line.ends_with("astryn-tools python a.py"));
    }

    #[test]
    fn only_a_plain_package_and_exact_version_are_accepted() {
        assert!(check_package("openpyxl", "3.1.5").is_ok());
        for (name, version) in [
            ("-r", "1"),
            ("a b", "1"),
            ("a\nRUN x", "1"),
            ("https://x/y", "1"),
            ("a", ">=1"),
            ("a", "1 && x"),
            ("a", ""),
        ] {
            assert!(check_package(name, version).is_err(), "{name} {version}");
        }
        let file = dockerfile(&[check_package("openpyxl", "3.1.5").unwrap()]);
        let install = file.find("openpyxl==3.1.5").unwrap();
        assert!(install < file.find("USER 10001").unwrap());
    }
}
