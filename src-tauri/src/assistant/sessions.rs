//! Start and track interactive coding sessions (`claude` or `antigravity`)
//! in allowlisted project folders after explicit owner approval.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::projects;
#[cfg(unix)]
use super::sessions_unix;
use crate::google::calendar;
use crate::local_docs;

pub const MAX_PROMPT_CHARS: usize = 4_000;
pub const SESSIONS_CHANGED_EVENT: &str = "assistant-sessions-changed";
#[cfg(not(any(windows, unix)))]
const UNSUPPORTED_MSG: &str = "Coding sessions don't work on this system.";
pub const UNKNOWN_PROJECT_MSG: &str = "That project is no longer allowed.";
const INVALID_ARGS_MSG: &str = "Invalid arguments.";
const MAX_SESSIONS_LIST: i64 = 50;
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
const GIT_OUTPUT_CAP: usize = 1024 * 1024;
pub(crate) const COMMAND_OUTPUT_CAP: usize = 64 * 1024;
const GIT_STDERR_CAP: usize = COMMAND_OUTPUT_CAP;

#[cfg(windows)]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodingTool {
    Claude,
    Antigravity,
}

impl CodingTool {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "claude" => Ok(Self::Claude),
            "antigravity" => Ok(Self::Antigravity),
            _ => Err("Tool must be \"claude\" or \"antigravity\".".to_string()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn exe_name(self) -> &'static str {
        match self {
            Self::Claude => "claude.exe",
            Self::Antigravity => "agy.exe",
        }
    }

    pub fn script_names(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["claude.cmd", "claude.bat"],
            Self::Antigravity => &["agy.cmd", "agy.bat"],
        }
    }

    /// Exact argument vector for an interactive session. Never includes a shell
    /// or any flag that skips permissions or changes the mode.
    pub fn args(self, prompt: &str) -> Vec<String> {
        match self {
            Self::Claude => vec![prompt.to_string()],
            Self::Antigravity => vec!["--prompt-interactive".to_string(), prompt.to_string()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedStart {
    pub project_id: i64,
    pub tool: CodingTool,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProjectEntry {
    pub id: i64,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SessionRow {
    pub id: i64,
    pub project_id: i64,
    pub project_name: String,
    pub tool: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub started_at: String,
    pub ended_at: Option<String>,
}

/// Public session row for the desktop UI and `list_coding_sessions`.
/// Never includes the project filesystem path, the stored pid, or the prompt.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub id: i64,
    pub project_id: i64,
    pub project_name: String,
    pub tool: String,
    pub status: String,
    pub exit_code: Option<i32>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub branch: Option<String>,
    pub changed_files: Option<usize>,
}

pub trait StartedProcess: Send + 'static {
    fn pid(&self) -> Option<u32>;
    fn wait(self: Box<Self>) -> Result<Option<i32>, String>;
}

pub trait SessionLauncher: Send + Sync {
    fn launch(
        &self,
        tool: CodingTool,
        project_dir: &Path,
        prompt: &str,
    ) -> Result<Box<dyn StartedProcess>, String>;
}

#[derive(Debug, Default)]
pub struct SystemLauncher;

struct RealProcess {
    child: std::process::Child,
}

impl StartedProcess for RealProcess {
    fn pid(&self) -> Option<u32> {
        Some(self.child.id())
    }

    fn wait(mut self: Box<Self>) -> Result<Option<i32>, String> {
        self.child
            .wait()
            .map(|status| status.code())
            .map_err(|_| "Failed while waiting for session.".to_string())
    }
}

impl SessionLauncher for SystemLauncher {
    fn launch(
        &self,
        tool: CodingTool,
        project_dir: &Path,
        prompt: &str,
    ) -> Result<Box<dyn StartedProcess>, String> {
        #[cfg(target_os = "macos")]
        {
            launch_mac(tool, project_dir, prompt)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            launch_linux(tool, project_dir, prompt)
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = (tool, project_dir, prompt);
            Err(UNSUPPORTED_MSG.to_string())
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;

            let cwd = std::env::current_dir().ok();
            let candidates = candidate_dirs(tool, |k| std::env::var_os(k));
            let program = resolve_program(
                tool,
                project_dir,
                cwd.as_deref(),
                std::env::var_os("PATH").as_deref(),
                &candidates,
                |p| p.is_file(),
            )?;
            // Guard against a symlinked executable inside an allowed folder pointing into the project or cwd.
            if let Ok(canon) = std::fs::canonicalize(&program) {
                if let Some(parent) = canon.parent() {
                    if is_forbidden_dir(parent, project_dir, cwd.as_deref()) {
                        return Err(format!(
                            "Could not find {} ({}). Install it first.",
                            tool.as_str(),
                            tool.exe_name()
                        ));
                    }
                }
            }
            let spec = build_launch_spec(
                tool,
                program,
                project_dir.to_path_buf(),
                prompt,
                std::env::vars_os(),
            );
            let mut cmd = std::process::Command::new(&spec.program);
            // Leave stdio inherited so Windows connects the child to the new console.
            cmd.args(&spec.args)
                .current_dir(&spec.cwd)
                .env_clear()
                .envs(spec.env)
                .creation_flags(CREATE_NEW_CONSOLE);
            let child = cmd
                .spawn()
                .map_err(|_| "Could not start the coding session.".to_string())?;
            Ok(Box::new(RealProcess { child }))
        }
    }
}

/// The tool's program on Mac or Linux, never one from the project folder.
#[cfg(unix)]
fn unix_program(tool: CodingTool, project_dir: &Path) -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().ok();
    let name = sessions_unix::program_name(tool);
    resolve_binary(
        name,
        project_dir,
        cwd.as_deref(),
        std::env::var_os("PATH").as_deref(),
        &sessions_unix::candidate_dirs(std::env::var_os("HOME")),
        |p| p.is_file(),
    )
    .ok_or_else(|| format!("Could not find {name}. Install it first."))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn launch_linux(
    tool: CodingTool,
    project_dir: &Path,
    prompt: &str,
) -> Result<Box<dyn StartedProcess>, String> {
    let program = unix_program(tool, project_dir)?;
    let (terminal, flags) = sessions_unix::LINUX_TERMINALS
        .iter()
        .find_map(|(name, flags)| find_binary(name, project_dir).map(|path| (path, *flags)))
        .ok_or_else(|| "Could not find a terminal app.".to_string())?;
    let child = std::process::Command::new(terminal)
        .args(sessions_unix::terminal_args(
            flags,
            &program,
            &tool.args(prompt),
        ))
        .current_dir(project_dir)
        .env_clear()
        .envs(child_env(std::env::vars_os()))
        .stdin(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start the coding session.".to_string())?;
    Ok(Box::new(RealProcess { child }))
}

#[cfg(target_os = "macos")]
struct MacProcess {
    dir: PathBuf,
}

#[cfg(target_os = "macos")]
impl StartedProcess for MacProcess {
    fn pid(&self) -> Option<u32> {
        None
    }

    fn wait(self: Box<Self>) -> Result<Option<i32>, String> {
        Ok(sessions_unix::wait_for_mac(
            &self.dir,
            Duration::from_secs(1),
        ))
    }
}

#[cfg(target_os = "macos")]
fn launch_mac(
    tool: CodingTool,
    project_dir: &Path,
    prompt: &str,
) -> Result<Box<dyn StartedProcess>, String> {
    use std::os::unix::fs::DirBuilderExt;

    let failed = |_| "Could not start the coding session.".to_string();
    let program = unix_program(tool, project_dir)?;
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|_| "Could not start the coding session.".to_string())?;
    let dir = std::env::temp_dir().join(format!(
        "astryn-session-{:016x}",
        u64::from_le_bytes(random)
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(failed)?;
    let script = sessions_unix::write_mac_session(&dir, &program, project_dir, &tool.args(prompt))
        .map_err(failed)?;
    let opened = std::process::Command::new("/usr/bin/open")
        .args(["-a", "Terminal"])
        .arg(&script)
        .env_clear()
        .envs(child_env(std::env::vars_os()))
        .status();
    if !opened.is_ok_and(|s| s.success()) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err("Could not open Terminal.".to_string());
    }
    Ok(Box::new(MacProcess { dir }))
}

/// Prompt must be 1 to 4,000 characters, contain no control characters except
/// `\n` and `\r`, and must not start with `-`.
pub fn validate_prompt(raw: &str) -> Result<String, String> {
    if raw
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r'))
    {
        return Err("Prompt cannot contain control characters except line breaks.".to_string());
    }
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > MAX_PROMPT_CHARS {
        return Err("Prompt must be 1 to 4,000 characters.".to_string());
    }
    if trimmed.starts_with('-') {
        return Err("Prompt cannot start with '-'.".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn validate_start_args(args: &Value) -> Result<ValidatedStart, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| INVALID_ARGS_MSG.to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "projectId" | "tool" | "prompt") {
            return Err(format!("Unknown field \"{key}\" in arguments."));
        }
    }
    let project_id = obj
        .get("projectId")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .ok_or_else(|| "Invalid projectId.".to_string())?;
    let tool_raw = obj
        .get("tool")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS_MSG.to_string())?;
    let tool = CodingTool::parse(tool_raw)?;
    let prompt_raw = obj
        .get("prompt")
        .and_then(Value::as_str)
        .ok_or_else(|| INVALID_ARGS_MSG.to_string())?;
    let prompt = validate_prompt(prompt_raw)?;
    Ok(ValidatedStart {
        project_id,
        tool,
        prompt,
    })
}

fn is_astryn_var(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"ASTRYN_")
}

/// Filter out environment variables whose name starts with `ASTRYN_` (ASCII
/// case-insensitive, matching Windows environment variable semantics).
pub fn child_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    vars.into_iter()
        .filter(|(k, _)| !is_astryn_var(k))
        .collect()
}

pub fn build_launch_spec(
    tool: CodingTool,
    program: PathBuf,
    cwd: PathBuf,
    prompt: &str,
    env_vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> LaunchSpec {
    LaunchSpec {
        program,
        args: tool.args(prompt),
        cwd,
        env: child_env(env_vars),
    }
}

fn normalize_for_cmp(p: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(p) {
        if let Some(plain) = local_docs::plain_path(&canon) {
            return PathBuf::from(plain);
        }
        return canon;
    }
    p.to_path_buf()
}

fn same_or_inside(candidate_dir: &Path, forbidden: &Path) -> bool {
    let cand = normalize_for_cmp(candidate_dir);
    let forb = normalize_for_cmp(forbidden);
    if cand.starts_with(&forb) {
        return true;
    }
    #[cfg(windows)]
    {
        let c = cand
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('/', "\\");
        let f = forb
            .to_string_lossy()
            .to_ascii_lowercase()
            .replace('/', "\\");
        let f_trim = f.trim_end_matches('\\');
        let c_trim = c.trim_end_matches('\\');
        if c_trim == f_trim {
            return true;
        }
        if let Some(rest) = c_trim.strip_prefix(f_trim) {
            return rest.starts_with('\\');
        }
    }
    false
}

pub(crate) fn is_forbidden_dir(dir: &Path, project_dir: &Path, cwd: Option<&Path>) -> bool {
    if same_or_inside(dir, project_dir) {
        return true;
    }
    if let Some(current) = cwd {
        // Only the folder itself: Astryn may be started from the home folder,
        // and the tools are installed below it.
        if same_or_inside(dir, current) && same_or_inside(current, dir) {
            return true;
        }
    }
    false
}

/// Usual per-user install folders on Windows for `claude.exe` and `agy.exe`,
/// plus `%APPDATA%\npm` so a script-only install produces the right message.
pub fn candidate_dirs(tool: CodingTool, env: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = env("USERPROFILE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let local = env("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let roaming = env("APPDATA").filter(|s| !s.is_empty()).map(PathBuf::from);
    match tool {
        CodingTool::Claude => {
            if let Some(h) = &home {
                dirs.push(h.join(".local").join("bin"));
                dirs.push(h.join(".claude").join("local"));
            }
            if let Some(l) = &local {
                dirs.push(l.join("Programs").join("claude"));
                dirs.push(l.join("Microsoft").join("WinGet").join("Links"));
            }
            if let Some(r) = &roaming {
                dirs.push(r.join("npm"));
            }
        }
        CodingTool::Antigravity => {
            if let Some(l) = &local {
                dirs.push(l.join("Programs").join("Antigravity").join("bin"));
                dirs.push(l.join("Programs").join("Antigravity"));
                dirs.push(l.join("Programs").join("antigravity"));
                dirs.push(l.join("agy").join("bin"));
                dirs.push(l.join("Microsoft").join("WinGet").join("Links"));
            }
            if let Some(h) = &home {
                dirs.push(h.join(".local").join("bin"));
            }
            if let Some(r) = &roaming {
                dirs.push(r.join("npm"));
            }
        }
    }
    dirs
}

/// Resolve the native `.exe` for `tool` from absolute `PATH` folders and usual
/// per-user install folders, never from `project_dir` or `cwd`.
/// Checks all allowed dirs for the native `.exe` before reporting a `.cmd`/`.bat`-only install.
pub fn resolve_program(
    tool: CodingTool,
    project_dir: &Path,
    cwd: Option<&Path>,
    path_var: Option<&OsStr>,
    candidate_dirs: &[PathBuf],
    is_file: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let mut allowed: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(path_var) {
            if dir.is_absolute() && !is_forbidden_dir(&dir, project_dir, cwd) {
                allowed.push(dir);
            }
        }
    }
    for dir in candidate_dirs {
        if dir.is_absolute() && !is_forbidden_dir(dir, project_dir, cwd) {
            allowed.push(dir.clone());
        }
    }

    let exe = tool.exe_name();
    for dir in &allowed {
        let p = dir.join(exe);
        if is_file(&p) {
            return Ok(p);
        }
    }

    for dir in &allowed {
        for script in tool.script_names() {
            let p = dir.join(script);
            if is_file(&p) {
                return Err(format!(
                    "Install the native version of {} first.",
                    tool.as_str()
                ));
            }
        }
    }

    Err(format!(
        "Could not find {} ({}). Install it first.",
        tool.as_str(),
        exe
    ))
}

/// Standard install folders outside `PATH` for helper CLI binaries.
#[cfg(windows)]
pub(crate) fn extra_binary_dirs(
    name: &str,
    env: impl Fn(&str) -> Option<OsString>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let pf = env("ProgramFiles")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let pf86 = env("ProgramFiles(x86)")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let local = env("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    match name {
        "git" => {
            for base in [pf, pf86].into_iter().flatten() {
                dirs.push(base.join("Git").join("cmd"));
                dirs.push(base.join("Git").join("bin"));
            }
            if let Some(l) = local {
                dirs.push(l.join("Programs").join("Git").join("cmd"));
            }
        }
        "gh" => {
            for base in [pf, pf86].into_iter().flatten() {
                dirs.push(base.join("GitHub CLI"));
            }
            if let Some(l) = local {
                dirs.push(l.join("Programs").join("GitHub CLI"));
                dirs.push(l.join("Microsoft").join("WinGet").join("Links"));
            }
        }
        _ => {}
    }
    dirs
}

/// Standard install folders outside `PATH` for helper CLI binaries.
#[cfg(not(windows))]
pub(crate) fn extra_binary_dirs(
    _name: &str,
    _env: impl Fn(&str) -> Option<OsString>,
) -> Vec<PathBuf> {
    vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
    ]
}

/// Resolve a binary by base name (e.g. `"git"`, `"gh"`) from absolute
/// `PATH` folders and `extra_dirs`, never from `project_dir` or `cwd` (including
/// symlink targets).
pub(crate) fn resolve_binary(
    name: &str,
    project_dir: &Path,
    cwd: Option<&Path>,
    path_var: Option<&OsStr>,
    extra_dirs: &[PathBuf],
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) && !name.to_ascii_lowercase().ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(path_var) {
            if dir.is_absolute() && !is_forbidden_dir(&dir, project_dir, cwd) {
                dirs.push(dir);
            }
        }
    }
    for dir in extra_dirs {
        if dir.is_absolute() && !is_forbidden_dir(dir, project_dir, cwd) {
            dirs.push(dir.clone());
        }
    }

    for dir in dirs {
        if dir.is_absolute() && !is_forbidden_dir(&dir, project_dir, cwd) {
            let p = dir.join(&exe_name);
            if is_file(&p) {
                if let Ok(canon) = std::fs::canonicalize(&p) {
                    if let Some(parent) = canon.parent() {
                        if is_forbidden_dir(parent, project_dir, cwd) {
                            continue;
                        }
                    }
                }
                return Some(p);
            }
        }
    }
    None
}

/// Find a helper CLI binary (`git`, `gh`) using the process environment
/// while ignoring `project_dir` and the current working directory.
pub(crate) fn find_binary(name: &str, project_dir: &Path) -> Option<PathBuf> {
    let cwd = std::env::current_dir().ok();
    let extra = extra_binary_dirs(name, |k| std::env::var_os(k));
    resolve_binary(
        name,
        project_dir,
        cwd.as_deref(),
        std::env::var_os("PATH").as_deref(),
        &extra,
        |p| p.is_file(),
    )
}

/// Resolve `git` from absolute `PATH` folders and standard install locations,
/// never from `project_dir` or `cwd`.
pub fn resolve_git_binary(
    project_dir: &Path,
    cwd: Option<&Path>,
    path_var: Option<&OsStr>,
    env: impl Fn(&str) -> Option<OsString>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let extra = extra_binary_dirs("git", env);
    resolve_binary("git", project_dir, cwd, path_var, &extra, is_file)
}

pub fn parse_branch(output: &str) -> Option<String> {
    let s = output.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Count changed files from `git status --porcelain=v1 -z`.
pub fn parse_porcelain_z_count(output: &str) -> usize {
    let mut count = 0;
    let mut parts = output.split('\0');
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        let status = &entry[..2];
        count += 1;
        if status.contains('R') || status.contains('C') {
            let _ = parts.next();
        }
    }
    count
}

async fn read_capped<R: AsyncRead + Unpin>(mut r: R, cap: usize) -> Result<Vec<u8>, ()> {
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        let n = r.read(&mut chunk).await.map_err(|_| ())?;
        if n == 0 {
            return Ok(buf);
        }
        if buf.len() + n > cap {
            return Err(());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandOutput {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub(crate) fn success(&self) -> bool {
        self.status == Some(0)
    }
}

pub(crate) type RunFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<CommandOutput, String>> + Send + 'a>>;

pub(crate) trait CommandRunner: Send + Sync {
    fn run<'a>(
        &'a self,
        program: &'a Path,
        args: &'a [String],
        dir: &'a Path,
        stdin: Option<&'a str>,
        timeout: Duration,
    ) -> RunFuture<'a>;
}

#[derive(Debug, Default)]
pub(crate) struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run<'a>(
        &'a self,
        program: &'a Path,
        args: &'a [String],
        dir: &'a Path,
        stdin: Option<&'a str>,
        timeout: Duration,
    ) -> RunFuture<'a> {
        Box::pin(exec_command(
            program,
            args,
            dir,
            stdin,
            &[],
            timeout,
            COMMAND_OUTPUT_CAP,
            COMMAND_OUTPUT_CAP,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn exec_command(
    program: &Path,
    args: &[String],
    dir: &Path,
    stdin_data: Option<&str>,
    extra_env: &[(&str, &str)],
    timeout: Duration,
    stdout_cap: usize,
    stderr_cap: usize,
) -> Result<CommandOutput, String> {
    if !program.is_absolute() {
        return Err("Program path must be absolute.".to_string());
    }
    let mut std_cmd = std::process::Command::new(program);
    std_cmd
        .args(args)
        .current_dir(dir)
        .env_clear()
        .envs(child_env(std::env::vars_os()))
        .env("GIT_TERMINAL_PROMPT", "0");
    for (k, v) in extra_env {
        std_cmd.env(k, v);
    }
    std_cmd
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std_cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut cmd = tokio::process::Command::from(std_cmd);
    cmd.kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|_| "Could not run the command.".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Could not capture command output.".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Could not capture command output.".to_string())?;
    let mut child_stdin = child.stdin.take();
    let bytes_in = stdin_data.map(|s| s.as_bytes().to_vec());
    let cap_err = || {
        format!(
            "Command output exceeded {} KB.",
            stdout_cap.min(stderr_cap) / 1024
        )
    };

    let work = async {
        let write_fut = async {
            if let (Some(mut pipe), Some(data)) = (child_stdin.take(), bytes_in) {
                let _ = pipe.write_all(&data).await;
                let _ = pipe.shutdown().await;
            }
            Ok::<(), ()>(())
        };
        let (_, out, err) = tokio::try_join!(
            write_fut,
            read_capped(stdout, stdout_cap),
            read_capped(stderr, stderr_cap),
        )
        .map_err(|_| cap_err())?;
        let status = child
            .wait()
            .await
            .map_err(|_| "Could not wait for the command.".to_string())?;
        Ok::<CommandOutput, String>(CommandOutput {
            status: status.code(),
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr: String::from_utf8_lossy(&err).into_owned(),
        })
    };
    match tokio::time::timeout(timeout, work).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(e)) => {
            let _ = child.kill().await;
            Err(e)
        }
        Err(_) => {
            let _ = child.kill().await;
            Err("The command timed out.".to_string())
        }
    }
}

async fn run_git(git_bin: &Path, project_dir: &Path, args: &[&str]) -> Option<String> {
    let mut full_args = vec![
        "-C".to_string(),
        project_dir.to_string_lossy().into_owned(),
        "-c".to_string(),
        "core.fsmonitor=false".to_string(),
    ];
    full_args.extend(args.iter().map(|s| (*s).to_string()));
    exec_command(
        git_bin,
        &full_args,
        project_dir,
        None,
        &[("GIT_OPTIONAL_LOCKS", "0")],
        GIT_TIMEOUT,
        GIT_OUTPUT_CAP,
        GIT_STDERR_CAP,
    )
    .await
    .ok()
    .filter(CommandOutput::success)
    .map(|o| o.stdout)
}

async fn inspect_git(project_path: &str) -> (Option<String>, Option<usize>) {
    let raw = project_path.to_string();
    let checked = tokio::task::spawn_blocking(move || {
        let dir = projects::check(Path::new(&raw)).ok()?;
        let git_bin = find_binary("git", &dir)?;
        Some((dir, git_bin))
    })
    .await
    .ok()
    .flatten();
    let Some((dir, git_bin)) = checked else {
        return (None, None);
    };
    let branch = run_git(&git_bin, &dir, &["branch", "--show-current"])
        .await
        .and_then(|s| parse_branch(&s));
    let changed = run_git(&git_bin, &dir, &["status", "--porcelain=v1", "-z"])
        .await
        .map(|s| parse_porcelain_z_count(&s));
    (branch, changed)
}

pub async fn load_project(
    pool: &SqlitePool,
    project_id: i64,
) -> Result<Option<ProjectEntry>, sqlx::Error> {
    sqlx::query_as::<_, ProjectEntry>("SELECT id, name, path FROM assistant_projects WHERE id = ?1")
        .bind(project_id)
        .fetch_optional(pool)
        .await
}

pub async fn insert_session(
    pool: &SqlitePool,
    project_id: i64,
    project_name: &str,
    tool: CodingTool,
    prompt: &str,
    pid: Option<u32>,
    started_at: &str,
) -> Result<i64, sqlx::Error> {
    let pid_i64 = pid.map(i64::from);
    let res = sqlx::query(
        "INSERT INTO assistant_sessions
           (project_id, project_name, tool, prompt, pid, status, started_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'running', ?6)",
    )
    .bind(project_id)
    .bind(project_name)
    .bind(tool.as_str())
    .bind(prompt)
    .bind(pid_i64)
    .bind(started_at)
    .execute(pool)
    .await?;
    Ok(res.last_insert_rowid())
}

pub async fn mark_ended(
    pool: &SqlitePool,
    id: i64,
    exit_code: Option<i32>,
    ended_at: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assistant_sessions
         SET status = 'ended', exit_code = ?1, ended_at = ?2
         WHERE id = ?3 AND status = 'running'",
    )
    .bind(exit_code)
    .bind(ended_at)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// On startup, any session still marked `running` becomes `unknown`.
/// A stored pid is never trusted.
pub async fn mark_running_unknown(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE assistant_sessions
         SET status = 'unknown'
         WHERE status = 'running'",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Re-check the project folder, launch the coding session via `launcher`,
/// store a `running` row, and spawn a waiter thread that records `ended` and
/// the exit code. Astryn never kills the child process.
pub async fn run_start_coding_session(
    pool: &SqlitePool,
    args: &Value,
    now: OffsetDateTime,
    launcher: Arc<dyn SessionLauncher>,
    on_end: Option<Box<dyn FnOnce() + Send + 'static>>,
) -> Result<String, String> {
    let start = validate_start_args(args)?;
    let project = load_project(pool, start.project_id)
        .await
        .map_err(|_| "Internal error.".to_string())?
        .ok_or_else(|| UNKNOWN_PROJECT_MSG.to_string())?;
    let raw_path = project.path.clone();
    let tool = start.tool;
    let prompt = start.prompt.clone();
    let proc = tokio::task::spawn_blocking(move || {
        let checked = projects::check(Path::new(&raw_path))?;
        launcher.launch(tool, &checked, &prompt)
    })
    .await
    .map_err(|_| "Internal error.".to_string())??;

    let started_at = calendar::format_instant(now);
    let session_id = insert_session(
        pool,
        project.id,
        &project.name,
        tool,
        &start.prompt,
        proc.pid(),
        &started_at,
    )
    .await
    .map_err(|_| "Internal error.".to_string())?;

    let pool_wait = pool.clone();
    let handle = tokio::runtime::Handle::current();
    let spawn_res = std::thread::Builder::new()
        .name(format!("astryn-session-{session_id}"))
        .spawn(move || {
            let exit_code = proc.wait().ok().flatten();
            let ended_at = calendar::format_instant(OffsetDateTime::now_utc());
            let _ = handle.spawn(async move {
                let _ = mark_ended(&pool_wait, session_id, exit_code, &ended_at).await;
                if let Some(notify) = on_end {
                    notify();
                }
            });
        });
    if spawn_res.is_err() {
        let _ = sqlx::query(
            "UPDATE assistant_sessions
             SET status = 'unknown'
             WHERE id = ?1 AND status = 'running'",
        )
        .bind(session_id)
        .execute(pool)
        .await;
    }

    Ok(format!(
        "Started {} session #{session_id} in {}.",
        tool.as_str(),
        project.name
    ))
}

pub async fn list_sessions(pool: &SqlitePool) -> Result<Vec<SessionView>, String> {
    let rows = sqlx::query_as::<_, SessionRow>(
        "SELECT id, project_id, project_name, tool, status, exit_code, started_at, ended_at
         FROM assistant_sessions
         ORDER BY id DESC
         LIMIT ?1",
    )
    .bind(MAX_SESSIONS_LIST)
    .fetch_all(pool)
    .await
    .map_err(|_| "Internal error.".to_string())?;

    let mut git_cache: HashMap<i64, (Option<String>, Option<usize>)> = HashMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let (branch, changed_files) = match git_cache.get(&row.project_id) {
            Some(cached) => cached.clone(),
            None => {
                let info = match load_project(pool, row.project_id).await.ok().flatten() {
                    Some(project) => inspect_git(&project.path).await,
                    None => (None, None),
                };
                git_cache.insert(row.project_id, info.clone());
                info
            }
        };
        out.push(SessionView {
            id: row.id,
            project_id: row.project_id,
            project_name: row.project_name,
            tool: row.tool,
            status: row.status,
            exit_code: row.exit_code,
            started_at: row.started_at,
            ended_at: row.ended_at,
            branch,
            changed_files,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::{approvals, store};
    use serde_json::json;
    use std::fs;
    use std::sync::{Arc, Mutex};

    async fn temp_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::init_pool(&dir.path().join("astryn/t.db"))
            .await
            .unwrap();
        (dir, pool)
    }

    fn canon_plain(p: &Path) -> PathBuf {
        let c = fs::canonicalize(p).unwrap();
        PathBuf::from(local_docs::plain_path(&c).unwrap())
    }

    fn make_git_repo(parent: &Path, name: &str) -> PathBuf {
        let repo = parent.join(name);
        fs::create_dir_all(repo.join(".git")).unwrap();
        canon_plain(&repo)
    }

    struct FakeProcess {
        pid: Option<u32>,
        rx: std::sync::mpsc::Receiver<Option<i32>>,
    }

    impl StartedProcess for FakeProcess {
        fn pid(&self) -> Option<u32> {
            self.pid
        }

        fn wait(self: Box<Self>) -> Result<Option<i32>, String> {
            Ok(self.rx.recv().ok().flatten())
        }
    }

    #[derive(Clone)]
    struct RecordedLaunch {
        tool: CodingTool,
        project_dir: PathBuf,
        prompt: String,
    }

    struct FakeLauncher {
        calls: Mutex<Vec<RecordedLaunch>>,
        exit_rx: Mutex<Option<std::sync::mpsc::Receiver<Option<i32>>>>,
    }

    impl FakeLauncher {
        fn new() -> (Arc<Self>, std::sync::mpsc::Sender<Option<i32>>) {
            let (tx, rx) = std::sync::mpsc::channel();
            (
                Arc::new(Self {
                    calls: Mutex::new(Vec::new()),
                    exit_rx: Mutex::new(Some(rx)),
                }),
                tx,
            )
        }
    }

    impl SessionLauncher for FakeLauncher {
        fn launch(
            &self,
            tool: CodingTool,
            project_dir: &Path,
            prompt: &str,
        ) -> Result<Box<dyn StartedProcess>, String> {
            self.calls.lock().unwrap().push(RecordedLaunch {
                tool,
                project_dir: project_dir.to_path_buf(),
                prompt: prompt.to_string(),
            });
            let rx = self
                .exit_rx
                .lock()
                .unwrap()
                .take()
                .expect("unexpected second launch");
            Ok(Box::new(FakeProcess {
                pid: Some(4242),
                rx,
            }))
        }
    }

    #[test]
    fn argument_list_is_exact_with_no_shell_or_permission_flags() {
        let prompt = "Fix the login bug";
        let claude_spec = build_launch_spec(
            CodingTool::Claude,
            PathBuf::from(r"C:\Users\me\.local\bin\claude.exe"),
            PathBuf::from(r"C:\work\app"),
            prompt,
            vec![
                (
                    OsString::from("PATH"),
                    OsString::from(r"C:\Windows\System32"),
                ),
                (OsString::from("ASTRYN_TOKEN"), OsString::from("secret")),
                (OsString::from("astryn_lower"), OsString::from("secret2")),
                (
                    OsString::from("USERPROFILE"),
                    OsString::from(r"C:\Users\me"),
                ),
            ],
        );
        assert_eq!(claude_spec.args, vec![prompt]);
        assert_eq!(claude_spec.cwd, PathBuf::from(r"C:\work\app"));
        assert_eq!(
            claude_spec.env,
            vec![
                (
                    OsString::from("PATH"),
                    OsString::from(r"C:\Windows\System32")
                ),
                (
                    OsString::from("USERPROFILE"),
                    OsString::from(r"C:\Users\me")
                ),
            ]
        );

        let agy_spec = build_launch_spec(
            CodingTool::Antigravity,
            PathBuf::from(r"C:\Users\me\AppData\Local\Programs\Antigravity\bin\agy.exe"),
            PathBuf::from(r"C:\work\app"),
            prompt,
            vec![],
        );
        assert_eq!(agy_spec.args, vec!["--prompt-interactive", prompt]);
    }

    #[test]
    fn hostile_prompts_are_refused_or_kept_as_one_argument() {
        for bad in [
            "",
            "   ",
            "\n\r\n",
            "-x",
            "--dangerously-skip-permissions",
            " -x",
            "\n-x",
            "hello\0world",
            "hello\x1b[31mred",
            "hello\tworld",
            "hello\x07bell",
            "hello\x7fdel",
        ] {
            assert!(
                validate_prompt(bad).is_err(),
                "expected hostile prompt {bad:?} to be refused"
            );
        }
        assert!(validate_prompt(&"a".repeat(MAX_PROMPT_CHARS + 1)).is_err());
        assert!(validate_prompt(&"a".repeat(MAX_PROMPT_CHARS)).is_ok());

        let hostile_ok = "Fix \"quotes\" and 'single' & echo pwned; rm -rf /\nline 2\r\nline 3";
        let validated = validate_start_args(&json!({
            "projectId": 1,
            "tool": "claude",
            "prompt": hostile_ok,
        }))
        .unwrap();
        assert_eq!(validated.prompt, hostile_ok);
        assert_eq!(CodingTool::Claude.args(&validated.prompt).len(), 1);
        assert_eq!(CodingTool::Claude.args(&validated.prompt)[0], hostile_ok);
        assert_eq!(
            CodingTool::Antigravity.args(&validated.prompt),
            vec!["--prompt-interactive", hostile_ok]
        );

        // Unknown fields and bad projectId / tool rejected.
        assert!(validate_start_args(&json!({
            "projectId": 1,
            "tool": "claude",
            "prompt": "ok",
            "extra": true
        }))
        .is_err());
        assert!(validate_start_args(&json!({
            "projectId": 0,
            "tool": "claude",
            "prompt": "ok"
        }))
        .is_err());
        assert!(validate_start_args(&json!({
            "projectId": 1,
            "tool": "bash",
            "prompt": "ok"
        }))
        .is_err());
    }

    #[test]
    fn tool_in_project_folder_cwd_or_relative_path_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let root = canon_plain(dir.path());
        let project = root.join("project");
        let project_bin = project.join("bin");
        let cwd = root.join("cwd");
        let good = root.join("good-bin");
        for d in [&project, &project_bin, &cwd, &good] {
            fs::create_dir_all(d).unwrap();
        }
        let planted_project = project.join("claude.exe");
        let planted_sub = project_bin.join("claude.exe");
        let planted_cwd = cwd.join("claude.exe");
        let rel_dir = PathBuf::from("relative-bin");
        let rel_exe = rel_dir.join("claude.exe");
        let good_exe = good.join("claude.exe");

        let only = |list: Vec<PathBuf>| move |p: &Path| list.iter().any(|item| item.as_path() == p);
        let hostile_path = std::env::join_paths([&project, &project_bin, &cwd, &rel_dir]).unwrap();

        let err = resolve_program(
            CodingTool::Claude,
            &project,
            Some(&cwd),
            Some(&hostile_path),
            &[],
            only(vec![
                planted_project.clone(),
                planted_sub.clone(),
                planted_cwd.clone(),
                rel_exe,
            ]),
        )
        .unwrap_err();
        assert!(err.contains("Could not find claude"), "{err}");

        // Started from a folder above the tool: the tool is still found.
        let from_parent = resolve_program(
            CodingTool::Claude,
            &project,
            Some(&root),
            Some(good.as_os_str()),
            &[],
            only(vec![good_exe.clone()]),
        );
        assert_eq!(from_parent.unwrap(), good_exe);

        // With a valid exe outside project and cwd, the allowed exe wins.
        let mixed_path = std::env::join_paths([&project, &cwd, &good]).unwrap();
        let found = resolve_program(
            CodingTool::Claude,
            &project,
            Some(&cwd),
            Some(&mixed_path),
            &[],
            only(vec![planted_project, planted_cwd, good_exe.clone()]),
        )
        .unwrap();
        assert_eq!(found, good_exe);
    }

    #[test]
    fn cmd_or_bat_only_is_refused_and_native_exe_wins() {
        let dir = tempfile::tempdir().unwrap();
        let root = canon_plain(dir.path());
        let project = root.join("project");
        let npm = root.join("npm");
        let native = root.join("native");
        for d in [&project, &npm, &native] {
            fs::create_dir_all(d).unwrap();
        }
        let path_both = std::env::join_paths([&npm, &native]).unwrap();

        // Only claude.cmd present.
        let claude_cmd = npm.join("claude.cmd");
        let err = resolve_program(
            CodingTool::Claude,
            &project,
            None,
            Some(&path_both),
            &[],
            |p| p == claude_cmd.as_path(),
        )
        .unwrap_err();
        assert_eq!(err, "Install the native version of claude first.");

        // Only agy.bat present.
        let agy_bat = npm.join("agy.bat");
        let err = resolve_program(
            CodingTool::Antigravity,
            &project,
            None,
            Some(&path_both),
            &[],
            |p| p == agy_bat.as_path(),
        )
        .unwrap_err();
        assert_eq!(err, "Install the native version of antigravity first.");

        // Both .cmd (earlier in PATH) and .exe (later in PATH) present: .exe wins.
        let claude_exe = native.join("claude.exe");
        let found = resolve_program(
            CodingTool::Claude,
            &project,
            None,
            Some(&path_both),
            &[],
            |p| p == claude_cmd.as_path() || p == claude_exe.as_path(),
        )
        .unwrap();
        assert_eq!(found, claude_exe);

        // .cmd inside the project folder is ignored, not reported as a script install.
        let proj_cmd = project.join("claude.cmd");
        let proj_path = std::env::join_paths([&project]).unwrap();
        let err = resolve_program(
            CodingTool::Claude,
            &project,
            None,
            Some(&proj_path),
            &[],
            |p| p == proj_cmd.as_path(),
        )
        .unwrap_err();
        assert!(err.contains("Could not find claude"), "{err}");
    }

    #[tokio::test]
    async fn nothing_starts_before_approval_and_waiter_records_ended_and_exit_code() {
        let (_d, pool) = temp_pool().await;
        let dir = tempfile::tempdir().unwrap();
        let root = canon_plain(dir.path());
        let repo = make_git_repo(&root, "demo");
        let proj_row = projects::add(&pool, repo.to_str().unwrap(), "2026-12-30T09:00:00Z")
            .await
            .unwrap();

        let (launcher, exit_tx) = FakeLauncher::new();
        let now_str = "2026-12-30T10:00:00Z";
        let now = calendar::parse_instant(now_str).unwrap();
        let prompt = "Add a test\nfor sessions";
        let args = json!({
            "projectId": proj_row.id,
            "tool": "antigravity",
            "prompt": prompt,
        });

        let (approval_id, summary) =
            approvals::propose(&pool, "start_coding_session", &args, now_str)
                .await
                .unwrap();
        assert!(summary.contains("antigravity"), "{summary}");
        assert!(summary.contains("project demo"), "{summary}");
        assert!(summary.contains("Add a test for sessions"), "{summary}");

        // Nothing started before approval.
        assert!(launcher.calls.lock().unwrap().is_empty());
        assert!(list_sessions(&pool).await.unwrap().is_empty());

        let approval_row = store::get_approval(&pool, approval_id)
            .await
            .unwrap()
            .unwrap();
        let good_digest = approvals::digest(&approval_row.kind, &approval_row.payload);

        // Wrong digest does not start anything.
        let l_bad = launcher.clone();
        let p_bad = pool.clone();
        let err = approvals::approve_inner(
            &pool,
            approval_id,
            "bad-digest",
            now,
            |_| true,
            |_, v| async move { run_start_coding_session(&p_bad, &v, now, l_bad, None).await },
        )
        .await
        .unwrap_err();
        assert_eq!(err, approvals::WRONG_DIGEST_MSG);
        assert!(launcher.calls.lock().unwrap().is_empty());

        // Exact approval starts exactly once.
        let l_ok = launcher.clone();
        let p_ok = pool.clone();
        let done = approvals::approve_inner(
            &pool,
            approval_id,
            &good_digest,
            now,
            |_| true,
            |_, v| async move { run_start_coding_session(&p_ok, &v, now, l_ok, None).await },
        )
        .await
        .unwrap();
        assert_eq!(done.status, "done");

        {
            let calls = launcher.calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].tool, CodingTool::Antigravity);
            assert_eq!(calls[0].project_dir, repo);
            assert_eq!(calls[0].prompt, prompt);
        }

        let running = list_sessions(&pool).await.unwrap();
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].project_name, "demo");
        assert_eq!(running[0].tool, "antigravity");
        assert_eq!(running[0].status, "running");
        assert_eq!(running[0].exit_code, None);
        assert_eq!(running[0].ended_at, None);

        // Let the fake process exit and wait for the waiter thread to update SQLite.
        exit_tx.send(Some(7)).unwrap();
        let mut updated = None;
        for _ in 0..100 {
            let rows = list_sessions(&pool).await.unwrap();
            if rows[0].status == "ended" {
                updated = Some(rows[0].clone());
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let ended = updated.expect("waiter thread should mark session ended");
        assert_eq!(ended.exit_code, Some(7));
        assert!(ended.ended_at.is_some());
    }

    #[tokio::test]
    async fn restart_marks_running_as_unknown_without_trusting_pid() {
        let (_d, pool) = temp_pool().await;
        // Store the current process's real live pid to prove pid is never trusted.
        let live_pid = Some(std::process::id());
        let running_id = insert_session(
            &pool,
            1,
            "astryn",
            CodingTool::Claude,
            "fix bug",
            live_pid,
            "2026-12-30T10:00:00Z",
        )
        .await
        .unwrap();
        let ended_id = insert_session(
            &pool,
            1,
            "astryn",
            CodingTool::Antigravity,
            "add test",
            live_pid,
            "2026-12-30T09:00:00Z",
        )
        .await
        .unwrap();
        mark_ended(&pool, ended_id, Some(0), "2026-12-30T09:05:00Z")
            .await
            .unwrap();

        mark_running_unknown(&pool).await.unwrap();

        let rows = list_sessions(&pool).await.unwrap();
        let r = rows.iter().find(|s| s.id == running_id).unwrap();
        assert_eq!(r.status, "unknown");
        assert_eq!(r.exit_code, None);
        assert_eq!(r.ended_at, None);

        let e = rows.iter().find(|s| s.id == ended_id).unwrap();
        assert_eq!(e.status, "ended");
        assert_eq!(e.exit_code, Some(0));
    }

    #[test]
    fn parses_git_branch_and_porcelain_z_counts() {
        assert_eq!(parse_branch("main\n"), Some("main".to_string()));
        assert_eq!(
            parse_branch("  feature/x \r\n"),
            Some("feature/x".to_string())
        );
        assert_eq!(parse_branch("  \n"), None);

        assert_eq!(parse_porcelain_z_count(""), 0);
        // Modified, untracked, renamed (takes 2 NUL segments), copied (takes 2 NUL segments).
        let porcelain = " M src/a.rs\0?? new file.txt\0R  new.rs\0old.rs\0C  copy.rs\0orig.rs\0";
        assert_eq!(parse_porcelain_z_count(porcelain), 4);
    }

    #[test]
    fn git_resolver_ignores_project_dir_and_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let root = canon_plain(dir.path());
        let project = root.join("project");
        let cwd = root.join("cwd");
        let name = if cfg!(windows) { "git.exe" } else { "git" };
        let planted_p = project.join(name);
        let planted_c = cwd.join(name);
        let path_var = std::env::join_paths([&project, &cwd]).unwrap();
        let found = resolve_git_binary(
            &project,
            Some(&cwd),
            Some(&path_var),
            |_| None,
            |p| p == planted_p.as_path() || p == planted_c.as_path(),
        );
        assert_eq!(found, None);
    }
}
