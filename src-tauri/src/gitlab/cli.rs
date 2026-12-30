//! Running the `glab` CLI. Security-sensitive: no shell is ever involved (an
//! argument vector goes straight to `execve`), every argument is validated
//! first, the call has a timeout and an output cap, and raw stdout/stderr is
//! reduced to a sanitized `GitlabError` kind before it leaves this module.
//! Tokens are never read: `glab auth status` is called without `--show-token`.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::GitlabError;

/// Largest stdout accepted from one call (a page of diffs is the biggest).
pub const OUTPUT_CAP: usize = 16 * 1024 * 1024;
const STDERR_CAP: usize = 64 * 1024;
const API_TIMEOUT: Duration = Duration::from_secs(45);
const AUTH_TIMEOUT: Duration = Duration::from_secs(15);

/// Where `glab` usually lives. A GUI app on macOS does not inherit the shell
/// `PATH`, so these are tried before `PATH`. Paths that don't exist on this OS
/// (e.g. the Windows ones on macOS) are simply skipped.
pub fn candidate_paths(
    home: Option<&Path>,
    env: impl Fn(&str) -> Option<OsString>,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = [
        "/opt/homebrew/bin/glab",
        "/usr/local/bin/glab",
        "/usr/bin/glab",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = home {
        out.push(home.join(".local/bin/glab"));
        out.push(home.join("scoop/shims/glab.exe"));
    }
    if let Some(dir) = env("LOCALAPPDATA") {
        out.push(PathBuf::from(dir).join("Programs/glab/glab.exe"));
    }
    if let Some(dir) = env("ProgramFiles") {
        out.push(PathBuf::from(dir).join("glab/glab.exe"));
    }
    out
}

/// The first candidate that is a file, else the first `PATH` entry holding
/// `glab`. Relative `PATH` entries are ignored so a planted binary in the
/// working directory can never be picked.
pub fn resolve_binary(
    candidates: &[PathBuf],
    path_var: Option<&OsStr>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(found) = candidates.iter().find(|c| is_file(c)) {
        return Some(found.clone());
    }
    let name = if cfg!(windows) { "glab.exe" } else { "glab" };
    std::env::split_paths(path_var?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|p| is_file(p))
}

/// `host` or `host:port`: what `--hostname` accepts. Starts alphanumeric, so
/// it can never read as a flag.
pub fn valid_host(host: &str) -> bool {
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let alnum = |b: u8| b.is_ascii_alphanumeric();
    let name_ok = !name.is_empty()
        && name.len() <= 253
        && alnum(name.as_bytes()[0])
        && alnum(name.as_bytes()[name.len() - 1])
        && name.bytes().all(|b| alnum(b) || matches!(b, b'.' | b'-'));
    let port_ok =
        port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
    name_ok && port_ok
}

/// An API path built by this app: starts with a letter (never `-`), only
/// path/query characters, no `..`, and no `:` (which `glab api` would expand).
pub fn valid_api_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 2048
        && path.as_bytes()[0].is_ascii_alphabetic()
        && !path.contains("..")
        && path.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'-' | b'.' | b'~' | b'%' | b'/' | b'?' | b'&' | b'=' | b','
                )
        })
}

/// The exact argument vector of a read-only API call.
pub fn api_args(host: Option<&str>, path: &str) -> Result<Vec<String>, GitlabError> {
    if !valid_api_path(path) {
        return Err(GitlabError::Malformed);
    }
    let mut args: Vec<String> = ["api", "--method", "GET"].map(String::from).to_vec();
    if let Some(host) = host {
        if !valid_host(host) {
            return Err(GitlabError::Malformed);
        }
        args.extend(["--hostname".to_string(), host.to_string()]);
    }
    args.push(path.to_string());
    Ok(args)
}

/// Reduce a failed call's output to a sanitized kind. The text is only
/// inspected here; none of it is returned.
pub fn classify_failure(stderr: &str, stdout: &str) -> GitlabError {
    let text = format!("{stderr}\n{stdout}").to_ascii_lowercase();
    let has = |needle: &str| text.contains(needle);
    let tokens: Vec<&str> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    let code = |n: &str| tokens.contains(&n);

    if code("401") || has("unauthorized") || has("not logged in") || has("no token") {
        GitlabError::NotLoggedIn
    } else if code("429") || has("too many requests") || has("rate limit") {
        GitlabError::RateLimited
    } else if ["500", "502", "503", "504"].iter().any(|c| code(c))
        || has("bad gateway")
        || has("service unavailable")
        || has("internal server error")
    {
        GitlabError::Server
    } else if code("403") || code("404") || has("forbidden") || has("not found") {
        GitlabError::Api
    } else if [
        "no such host",
        "dial tcp",
        "connection refused",
        "connection reset",
        "timeout",
        "timed out",
        "network is unreachable",
        "no route to host",
        "tls",
        "certificate",
        "eof",
    ]
    .iter()
    .any(|n| has(n))
    {
        GitlabError::Network
    } else {
        GitlabError::Api
    }
}

/// Hostnames glab reports being logged in to, from `glab auth status` output
/// (`✓ Logged in to gitlab.com as name (…)`). Tokens are never part of it.
pub fn parse_auth_hosts(output: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for line in output.lines() {
        let Some((_, rest)) = line.split_once("Logged in to ") else {
            continue;
        };
        let host = rest.split_whitespace().next().unwrap_or("");
        if valid_host(host) && !hosts.iter().any(|h| h == host) {
            hosts.push(host.to_string());
        }
    }
    hosts
}

pub struct Captured {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

async fn read_capped<R: AsyncRead + Unpin>(mut r: R, cap: usize) -> Result<Vec<u8>, GitlabError> {
    let mut buf = Vec::new();
    // Heap-allocated: lives across await; an array bloats every caller's future and overflows Windows' main-thread stack.
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        let n = r.read(&mut chunk).await.map_err(|_| GitlabError::Network)?;
        if n == 0 {
            return Ok(buf);
        }
        if buf.len() + n > cap {
            return Err(GitlabError::Malformed);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// Run `binary` with an argument vector (no shell), bounded in time and output.
/// The child is killed on timeout, on exceeding `cap`, and on drop.
pub async fn run_capture(
    binary: &Path,
    args: &[String],
    timeout: Duration,
    cap: usize,
) -> Result<Captured, GitlabError> {
    let mut std_cmd = std::process::Command::new(binary);
    std_cmd
        .args(args)
        // Never let glab infer a host from a git repository we happen to be in.
        .current_dir(std::env::temp_dir())
        .env("NO_COLOR", "1")
        .env("NO_PROMPT", "1")
        .env("GLAB_CHECK_UPDATE", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std_cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut cmd = Command::from(std_cmd);
    cmd.kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|_| GitlabError::NotInstalled)?;
    let stdout = child.stdout.take().ok_or(GitlabError::Malformed)?;
    let stderr = child.stderr.take().ok_or(GitlabError::Malformed)?;

    let run = async {
        let (out, err) =
            tokio::try_join!(read_capped(stdout, cap), read_capped(stderr, STDERR_CAP))?;
        let status = child.wait().await.map_err(|_| GitlabError::Network)?;
        Ok(Captured {
            success: status.success(),
            stdout: out,
            stderr: String::from_utf8_lossy(&err).into_owned(),
        })
    };
    let result = match tokio::time::timeout(timeout, run).await {
        Ok(result) => result,
        Err(_) => Err(GitlabError::Network),
    };
    if result.is_err() {
        let _ = child.kill().await;
    }
    result
}

/// How the app reaches `glab`. Cheap to clone.
#[derive(Clone)]
pub struct GlabCli {
    candidates: Vec<PathBuf>,
    path_var: Option<OsString>,
}

impl GlabCli {
    pub fn system() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        Self {
            candidates: candidate_paths(home.as_deref(), |k| std::env::var_os(k)),
            path_var: std::env::var_os("PATH"),
        }
    }

    #[cfg(test)]
    pub fn with_candidates(candidates: Vec<PathBuf>, path_var: Option<OsString>) -> Self {
        Self {
            candidates,
            path_var,
        }
    }

    /// The `glab` binary, resolved fresh each call so an install is noticed
    /// without a restart. The filesystem probes run off the async executor.
    pub async fn binary(&self) -> Result<PathBuf, GitlabError> {
        let (candidates, path_var) = (self.candidates.clone(), self.path_var.clone());
        tokio::task::spawn_blocking(move || {
            resolve_binary(&candidates, path_var.as_deref(), |p| p.is_file())
        })
        .await
        .map_err(|_| GitlabError::Network)?
        .ok_or(GitlabError::NotInstalled)
    }

    /// `glab api <path>` as JSON, against `host` (or glab's default host).
    pub async fn api(&self, host: Option<&str>, path: &str) -> Result<Value, GitlabError> {
        let args = api_args(host, path)?;
        let out = run_capture(&self.binary().await?, &args, API_TIMEOUT, OUTPUT_CAP).await?;
        if !out.success {
            return Err(classify_failure(
                &out.stderr,
                &String::from_utf8_lossy(&out.stdout[..out.stdout.len().min(STDERR_CAP)]),
            ));
        }
        serde_json::from_slice(&out.stdout).map_err(|_| GitlabError::Malformed)
    }

    /// Hosts glab is logged in to. Best effort: any failure is an empty list
    /// (glab prints the report on stderr and exits non-zero if any host fails).
    pub async fn auth_hosts(&self) -> Vec<String> {
        let Ok(binary) = self.binary().await else {
            return Vec::new();
        };
        let args = ["auth".to_string(), "status".to_string()];
        match run_capture(&binary, &args, AUTH_TIMEOUT, STDERR_CAP).await {
            Ok(out) => parse_auth_hosts(&format!(
                "{}\n{}",
                out.stderr,
                String::from_utf8_lossy(&out.stdout)
            )),
            Err(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_come_before_path_and_the_first_existing_wins() {
        let candidates = vec![
            PathBuf::from("/opt/homebrew/bin/glab"),
            PathBuf::from("/usr/local/bin/glab"),
        ];
        let path = OsString::from("/usr/bin:/bin");
        let only =
            |want: &'static [&'static str]| move |p: &Path| want.contains(&p.to_str().unwrap());

        // Both a candidate and a PATH entry exist: the candidate wins.
        assert_eq!(
            resolve_binary(
                &candidates,
                Some(&path),
                only(&["/usr/local/bin/glab", "/usr/bin/glab"])
            ),
            Some(PathBuf::from("/usr/local/bin/glab"))
        );
        // Earlier candidates beat later ones.
        assert_eq!(
            resolve_binary(
                &candidates,
                None,
                only(&["/opt/homebrew/bin/glab", "/usr/local/bin/glab"])
            ),
            Some(PathBuf::from("/opt/homebrew/bin/glab"))
        );
        // Falls back to PATH.
        if !cfg!(windows) {
            assert_eq!(
                resolve_binary(&candidates, Some(&path), only(&["/usr/bin/glab"])),
                Some(PathBuf::from("/usr/bin/glab"))
            );
        }
        assert_eq!(resolve_binary(&candidates, Some(&path), |_| false), None);
        assert_eq!(resolve_binary(&candidates, None, |_| false), None);
    }

    #[test]
    fn relative_path_entries_are_never_used() {
        if cfg!(windows) {
            return;
        }
        let path = OsString::from(".:bin:/usr/bin");
        let found = resolve_binary(&[], Some(&path), |p| {
            p.is_relative() || p == Path::new("/usr/bin/glab")
        });
        assert_eq!(found, Some(PathBuf::from("/usr/bin/glab")));
    }

    #[test]
    fn default_candidates_cover_brew_home_and_windows_dirs() {
        let env = |k: &str| match k {
            "LOCALAPPDATA" => Some(OsString::from("/L")),
            "ProgramFiles" => Some(OsString::from("/P")),
            _ => None,
        };
        let c = candidate_paths(Some(Path::new("/h")), env);
        assert_eq!(c[0], PathBuf::from("/opt/homebrew/bin/glab"));
        assert!(c.contains(&PathBuf::from("/h/.local/bin/glab")));
        assert!(c.contains(&PathBuf::from("/L/Programs/glab/glab.exe")));
        assert!(c.contains(&PathBuf::from("/P/glab/glab.exe")));
        assert_eq!(candidate_paths(None, |_| None).len(), 3);
    }

    #[test]
    fn hosts_and_paths_are_validated_before_use() {
        for ok in [
            "gitlab.com",
            "git.example.co.uk",
            "gitlab.internal:8443",
            "10.0.0.5",
        ] {
            assert!(valid_host(ok), "{ok}");
        }
        for bad in [
            "",
            "-x",
            "a b",
            "a/b",
            "h:",
            "h:123456",
            "h:x",
            "evil.com;rm",
            "--hostname",
            ".x",
            "x.",
        ] {
            assert!(!valid_host(bad), "{bad}");
        }
        assert!(valid_api_path(
            "projects/g%2Fp/merge_requests?state=opened&page=2"
        ));
        for bad in [
            "",
            "-flag",
            "/user",
            "projects/a:b",
            "a/../b",
            "user name",
            "user;x",
            "x\n",
        ] {
            assert!(!valid_api_path(bad), "{bad:?}");
        }
    }

    #[test]
    fn api_args_are_a_read_only_vector_with_optional_hostname() {
        assert_eq!(
            api_args(None, "user").unwrap(),
            ["api", "--method", "GET", "user"]
        );
        assert_eq!(
            api_args(Some("git.example.com"), "user").unwrap(),
            [
                "api",
                "--method",
                "GET",
                "--hostname",
                "git.example.com",
                "user"
            ]
        );
        assert_eq!(api_args(Some("--x"), "user"), Err(GitlabError::Malformed));
        assert_eq!(api_args(None, "-X"), Err(GitlabError::Malformed));
    }

    #[test]
    fn failures_map_to_distinct_sanitized_kinds() {
        let k = |stderr: &str| classify_failure(stderr, "");
        assert_eq!(
            k("glab: 401 Unauthorized (HTTP 401)"),
            GitlabError::NotLoggedIn
        );
        assert_eq!(k("x No token provided"), GitlabError::NotLoggedIn);
        assert_eq!(
            k("{\"message\":\"401 Unauthorized\"}"),
            GitlabError::NotLoggedIn
        );
        assert_eq!(k("HTTP 429 Too Many Requests"), GitlabError::RateLimited);
        assert_eq!(k("glab: 502 Bad Gateway"), GitlabError::Server);
        assert_eq!(k("glab: 404 Not Found (HTTP 404)"), GitlabError::Api);
        assert_eq!(k("403 Forbidden"), GitlabError::Api);
        assert_eq!(
            k("Get \"https://gitlab.com/api/v4/user\": dial tcp: lookup gitlab.com: no such host"),
            GitlabError::Network
        );
        assert_eq!(k("net/http: TLS handshake timeout"), GitlabError::Network);
        assert_eq!(k("something unexpected"), GitlabError::Api);
        // A port number is not an HTTP status.
        assert_eq!(k("host gitlab.example.com:4010 odd"), GitlabError::Api);
    }

    #[test]
    fn auth_status_hosts_are_read_without_tokens() {
        let out = "gitlab.com\n  ✓ Logged in to gitlab.com as me (/Users/me/.config/glab-cli/config.yml)\n  ✓ Token found: **************\n\
                   git.example.com:8443\n  ✓ Logged in to git.example.com:8443 as me2 (/x)\n  ✓ Logged in to gitlab.com as me (/x)\n\
                   old.example.com\n  x old.example.com: API call failed: 401 Unauthorized\n";
        assert_eq!(
            parse_auth_hosts(out),
            ["gitlab.com", "git.example.com:8443"]
        );
        assert!(parse_auth_hosts("x No token provided").is_empty());
    }

    #[tokio::test]
    async fn missing_binary_is_not_installed() {
        let cli = GlabCli::with_candidates(vec![PathBuf::from("/nonexistent/glab")], None);
        assert_eq!(cli.binary().await, Err(GitlabError::NotInstalled));
        assert_eq!(cli.api(None, "user").await, Err(GitlabError::NotInstalled));
        assert!(cli.auth_hosts().await.is_empty());
    }

    #[test]
    fn the_futures_stay_small_enough_for_the_main_thread() {
        let cli = GlabCli::with_candidates(vec![], None);
        let api = cli.api(None, "user");
        let auth = cli.auth_hosts();
        let api_size = std::mem::size_of_val(&api);
        let auth_size = std::mem::size_of_val(&auth);
        assert!(api_size < 8 * 1024, "api future is {api_size} bytes");
        assert!(
            auth_size < 8 * 1024,
            "auth_hosts future is {auth_size} bytes"
        );
    }

    #[cfg(unix)]
    mod process {
        use super::*;

        const SH: &str = "/bin/sh";
        fn args(a: &[&str]) -> Vec<String> {
            a.iter().map(|s| s.to_string()).collect()
        }

        #[tokio::test]
        async fn arguments_reach_the_child_verbatim_with_no_shell() {
            let out = run_capture(
                Path::new("/bin/echo"),
                &args(&["a b", "$HOME", ";echo pwned", "`id`"]),
                Duration::from_secs(5),
                1024,
            )
            .await
            .unwrap();
            assert!(out.success);
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                "a b $HOME ;echo pwned `id`\n"
            );
        }

        #[tokio::test]
        async fn failure_keeps_stderr_for_classification_only() {
            let out = run_capture(
                Path::new(SH),
                &args(&["-c", "echo '404 Not Found' >&2; exit 3"]),
                Duration::from_secs(5),
                1024,
            )
            .await
            .unwrap();
            assert!(!out.success);
            assert_eq!(classify_failure(&out.stderr, ""), GitlabError::Api);
        }

        #[tokio::test]
        async fn output_over_the_cap_is_rejected() {
            let r = run_capture(
                Path::new(SH),
                &args(&["-c", "head -c 100000 /dev/zero"]),
                Duration::from_secs(5),
                1000,
            )
            .await;
            assert_eq!(r.err(), Some(GitlabError::Malformed));
        }

        #[tokio::test]
        async fn a_hung_child_times_out() {
            let started = std::time::Instant::now();
            let r = run_capture(
                Path::new(SH),
                &args(&["-c", "exec sleep 30"]),
                Duration::from_millis(150),
                1000,
            )
            .await;
            assert_eq!(r.err(), Some(GitlabError::Network));
            assert!(started.elapsed() < Duration::from_secs(5));
        }
    }
}
