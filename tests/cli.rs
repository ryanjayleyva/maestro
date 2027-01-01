//! Runs the built `maestro` binary and checks exit codes and output streams.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const FILES: [&str; 3] = [
    "CLAUDE.md",
    ".claude/settings.local.json",
    "docs/agent-teams/README.md",
];

/// A unique empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        // Tests in one binary run in parallel, so the pid alone is not unique.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "maestro-cli-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        TempDir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn maestro(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_maestro"))
        .args(args)
        .output()
        .unwrap()
}

fn add(dir: &Path) -> Output {
    maestro(&["add", "claude-tmux", "--dir", dir.to_str().unwrap()])
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn add_installs_all_files_and_second_run_skips_them() {
    let dir = TempDir::new();

    let first = add(dir.path());
    assert_eq!(first.status.code(), Some(0));
    let stdout = text(&first.stdout);
    for file in FILES {
        assert!(stdout.contains(&format!("added: {file}")), "{stdout}");
        assert!(dir.path().join(file).is_file(), "{file}");
    }

    let second = add(dir.path());
    assert_eq!(second.status.code(), Some(0));
    let stdout = text(&second.stdout);
    for file in FILES {
        assert!(
            stdout.contains(&format!("skipped (exists): {file}")),
            "{stdout}"
        );
    }
    assert!(!stdout.contains("added:"), "{stdout}");
}

#[test]
fn unknown_flag_is_a_usage_error() {
    let output = maestro(&["add", "claude-tmux", "--bogus"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(stderr.starts_with("maestro:"), "{stderr}");
    assert!(stderr.contains("usage:"), "{stderr}");
}

#[test]
fn dir_without_a_value_is_a_usage_error() {
    let output = maestro(&["add", "claude-tmux", "--dir"]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("maestro:"), "{stderr}");
    assert!(stderr.contains("usage:"), "{stderr}");
}

#[test]
fn a_file_blocking_a_directory_fails_only_that_file() {
    let dir = TempDir::new();
    fs::write(dir.path().join("docs"), "mine").unwrap();

    let output = add(dir.path());
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("failed:"));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("added: CLAUDE.md"), "{stdout}");
    assert!(
        stdout.contains("added: .claude/settings.local.json"),
        "{stdout}"
    );
    assert_eq!(fs::read_to_string(dir.path().join("docs")).unwrap(), "mine");
}

#[test]
fn closed_stdout_is_not_a_panic() {
    let dir = TempDir::new();
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);

    let output = Command::new(env!("CARGO_BIN_EXE_maestro"))
        .args(["add", "claude-tmux", "--dir", dir.path().to_str().unwrap()])
        .stdout(writer)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    for file in FILES {
        assert!(dir.path().join(file).is_file(), "{file}");
    }
}

#[test]
fn closed_stderr_keeps_the_failure_exit_code() {
    let dir = TempDir::new();
    fs::write(dir.path().join("docs"), "mine").unwrap();
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);

    let output = Command::new(env!("CARGO_BIN_EXE_maestro"))
        .args(["add", "claude-tmux", "--dir", dir.path().to_str().unwrap()])
        .stderr(writer)
        .stdout(Stdio::piped())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stdout).contains("added: CLAUDE.md"));
}

/// Runs `maestro doctor` with `PATH` limited to `path_dir`, so the result does not
/// depend on whether tmux is installed on the machine running the tests.
fn doctor(path_dir: &Path, tmux_var: Option<&str>) -> Output {
    doctor_command(path_dir, tmux_var).output().unwrap()
}

fn doctor_command(path_dir: &Path, tmux_var: Option<&str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_maestro"));
    command.arg("doctor").env("PATH", path_dir);
    match tmux_var {
        Some(value) => command.env("TMUX", value),
        None => command.env_remove("TMUX"),
    };
    command
}

/// A directory holding an executable `tmux` shell script with the given body.
///
/// A portable script rather than a symlink to `/usr/bin/true`, whose location varies.
/// `fs::write` closes the file before `set_permissions` and before any exec, so the
/// script is never executed while a write handle is open.
#[cfg(unix)]
fn dir_with_fake_tmux(body: &str) -> TempDir {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let tmux = dir.path().join("tmux");
    fs::write(&tmux, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&tmux, fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// A fake tmux that reports version 3.4 for `-V` and fails for anything else.
#[cfg(unix)]
fn dir_with_healthy_tmux() -> TempDir {
    dir_with_fake_tmux("[ \"$1\" = \"-V\" ] && { echo 'tmux 3.4'; exit 0; }\nexit 1")
}

#[test]
fn doctor_reports_missing_tmux_and_fails() {
    let empty = TempDir::new();

    let output = doctor(empty.path(), None);

    assert_eq!(output.status.code(), Some(1));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("tmux: not found on PATH"), "{stdout}");
    assert!(stdout.contains("session: not inside tmux"), "{stdout}");
    assert!(stdout.contains("hint: install tmux"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn doctor_passes_with_tmux_outside_a_session() {
    let bin = dir_with_healthy_tmux();

    let output = doctor(bin.path(), None);

    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("tmux: found (tmux 3.4)"), "{stdout}");
    assert!(stdout.contains("session: not inside tmux"), "{stdout}");
    assert!(!stdout.contains("hint:"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn doctor_detects_a_session_without_printing_the_variable() {
    let bin = dir_with_healthy_tmux();

    let output = doctor(bin.path(), Some("/private/socket,1234,0"));

    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("session: inside tmux"), "{stdout}");
    for stream in [stdout, text(&output.stderr)] {
        for fragment in ["/private/socket", "1234,0", "1234"] {
            assert!(!stream.contains(fragment), "{fragment} in {stream}");
        }
    }
}

#[cfg(unix)]
#[test]
fn doctor_treats_an_empty_tmux_variable_as_outside_a_session() {
    let bin = dir_with_healthy_tmux();

    let output = doctor(bin.path(), Some(""));

    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("session: not inside tmux"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn doctor_fails_when_tmux_exits_with_an_error() {
    let bin = dir_with_fake_tmux("exit 3");

    let output = doctor(bin.path(), None);

    assert_eq!(output.status.code(), Some(1));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("tmux: `tmux -V` failed ("), "{stdout}");
    assert!(stdout.contains("hint: check that tmux works"), "{stdout}");
    assert!(!stdout.contains("install"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn doctor_reports_a_tmux_that_cannot_be_executed() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let tmux = dir.path().join("tmux");
    fs::write(&tmux, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&tmux, fs::Permissions::from_mode(0o644)).unwrap();

    let output = doctor(dir.path(), None);

    assert_eq!(output.status.code(), Some(1));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("tmux: cannot run tmux:"), "{stdout}");
    assert!(!stdout.contains("install"), "{stdout}");
}

/// A closed stdout pipe is a quiet non-failure (`BrokenPipe`), as for `add`.
#[cfg(unix)]
#[test]
fn doctor_with_closed_stdout_is_not_a_panic() {
    let bin = dir_with_healthy_tmux();
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);

    let output = doctor_command(bin.path(), None)
        .stdout(writer)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
}

/// Unlike a closed pipe, a full device is a real write failure: exit 1 and a message.
#[cfg(target_os = "linux")]
#[test]
fn doctor_fails_when_output_cannot_be_written() {
    let bin = dir_with_healthy_tmux();
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();

    let output = doctor_command(bin.path(), None)
        .stdout(full)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("cannot write output"), "{stderr}");
}

#[test]
fn doctor_rejects_dir_as_usage_error() {
    let output = maestro(&["doctor", "--dir", "x"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("--dir is only valid with add"), "{stderr}");
    assert!(stderr.contains("usage:"), "{stderr}");
    assert!(stderr.contains("maestro doctor"), "{stderr}");
}
