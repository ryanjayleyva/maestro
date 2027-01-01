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
