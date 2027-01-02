//! Opening a coding session in a terminal on Mac and Linux.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::sessions::CodingTool;

/// Linux terminals, each with what goes before the command. The flags keep the
/// process we start alive until the session ends.
pub const LINUX_TERMINALS: [(&str, &[&str]); 7] = [
    ("gnome-terminal", &["--wait", "--"]),
    ("konsole", &["--nofork", "-e"]),
    ("xfce4-terminal", &["--disable-server", "-x"]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("foot", &[]),
    ("xterm", &["-e"]),
];

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// The Mac's Terminal only opens files. This script is always these same words:
/// every value is read from a file beside it, so no input is ever read as shell
/// code.
pub const MAC_SCRIPT: &str = r#"#!/bin/sh
dir=$(dirname "$0")
trap 'echo "$?" > "$dir/exit"' EXIT
trap 'exit 129' HUP INT TERM
cd "$(cat "$dir/cwd")" || exit 1
program=$(cat "$dir/program")
flag=$(cat "$dir/flag")
prompt=$(cat "$dir/prompt")
if [ -n "$flag" ]; then
  "$program" "$flag" "$prompt"
else
  "$program" "$prompt"
fi
"#;

pub fn program_name(tool: CodingTool) -> &'static str {
    match tool {
        CodingTool::Claude => "claude",
        CodingTool::Antigravity => "agy",
    }
}

/// Usual install folders, for apps that don't get the terminal's search path.
pub fn candidate_dirs(home: Option<OsString>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = home.filter(|h| !h.is_empty()).map(PathBuf::from) {
        for sub in [".local/bin", ".claude/local", ".npm-global/bin"] {
            dirs.push(home.join(sub));
        }
    }
    for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        dirs.push(PathBuf::from(dir));
    }
    dirs
}

/// The arguments for a Linux terminal: its own, then the program and its
/// arguments, each one separate.
pub fn terminal_args(prefix: &[&str], program: &Path, args: &[String]) -> Vec<OsString> {
    prefix
        .iter()
        .map(OsString::from)
        .chain([program.as_os_str().to_os_string()])
        .chain(args.iter().map(OsString::from))
        .collect()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// Writes the fixed script and the values it reads into `dir`, and returns the
/// script's path.
pub fn write_mac_session(
    dir: &Path,
    program: &Path,
    project_dir: &Path,
    args: &[String],
) -> std::io::Result<PathBuf> {
    // `args` is the prompt, perhaps after one flag.
    let (flag, prompt) = match args {
        [flag, prompt] => (flag.as_str(), prompt.as_str()),
        [prompt] => ("", prompt.as_str()),
        _ => return Err(std::io::ErrorKind::InvalidInput.into()),
    };
    fs::write(dir.join("cwd"), project_dir.as_os_str().as_encoded_bytes())?;
    fs::write(dir.join("program"), program.as_os_str().as_encoded_bytes())?;
    fs::write(dir.join("flag"), flag)?;
    fs::write(dir.join("prompt"), prompt)?;
    let script = dir.join("session.command");
    fs::write(&script, MAC_SCRIPT)?;
    #[cfg(unix)]
    fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(script)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// Waits for the Mac script to note how it ended, then removes its folder.
/// `None` if the folder goes away first.
pub fn wait_for_mac(dir: &Path, poll: Duration) -> Option<i32> {
    let exit = dir.join("exit");
    let code = loop {
        if let Ok(text) = fs::read_to_string(&exit) {
            if text.ends_with('\n') {
                break text.trim().parse().ok();
            }
        }
        if !dir.is_dir() {
            break None;
        }
        std::thread::sleep(poll);
    };
    let _ = fs::remove_dir_all(dir);
    code
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    /// Runs the Mac script with `sh` against a program that records what it got.
    fn run(args: &[String]) -> (Vec<String>, PathBuf, Option<i32>) {
        let work = tempfile::tempdir().unwrap();
        let project = work.path().join("my project's $HOME");
        let session = work.path().join("session");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&session).unwrap();
        let program = work.path().join("fake tool");
        fs::write(
            &program,
            "#!/bin/sh\npwd > \"$0.cwd\"\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done > \"$0.args\"\nexit 3\n",
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let script = write_mac_session(&session, &program, &project, args).unwrap();
        let status = Command::new("/bin/sh").arg(&script).status().unwrap();
        assert_eq!(status.code(), Some(3));
        let got = fs::read_to_string(work.path().join("fake tool.args")).unwrap();
        let got = got.split_terminator('\0').map(str::to_string).collect();
        let cwd = PathBuf::from(
            fs::read_to_string(work.path().join("fake tool.cwd"))
                .unwrap()
                .trim_end(),
        );
        assert_eq!(cwd.file_name(), project.file_name());
        let code = wait_for_mac(&session, Duration::from_millis(10));
        assert!(!session.exists());
        (got, cwd, code)
    }

    #[test]
    fn a_prompt_reaches_the_tool_as_typed_and_runs_nothing() {
        let prompt = "fix \"this\"; `touch bad` $(touch bad) 'and' $HOME\nsecond line & | > x";
        for args in [
            vec![prompt.to_string()],
            vec!["--prompt-interactive".to_string(), prompt.to_string()],
        ] {
            let (got, _, code) = run(&args);
            assert_eq!(got, args);
            assert_eq!(code, Some(3));
        }
        assert!(!Path::new("bad").exists());
    }

    #[test]
    fn a_linux_terminal_gets_each_argument_separately() {
        let args = terminal_args(
            &["--wait", "--"],
            Path::new("/usr/bin/claude"),
            &["a \"b\" $c\nd".to_string()],
        );
        assert_eq!(
            args,
            ["--wait", "--", "/usr/bin/claude", "a \"b\" $c\nd"].map(OsString::from)
        );
        assert!(LINUX_TERMINALS
            .iter()
            .all(|(_, flags)| !flags.iter().any(|f| f.contains("skip"))));
    }
}
