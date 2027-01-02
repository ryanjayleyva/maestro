//! Runs the built `maestro` binary and checks exit codes and output streams.

use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};

mod common;
use common::{FILES, SETTINGS, TempDir, heading, template_file};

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

// ---- rich output, `--color` and `print` ----------------------------------

const ESC: char = '\x1b';

/// Visible width after removing the ANSI SGR sequences maestro emits.
fn visible_len(line: &str) -> usize {
    let mut len = 0;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ESC {
            while let Some(&next) = chars.peek() {
                chars.next();
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            len += 1;
        }
    }
    len
}

/// Runs maestro with piped streams and no color-related environment, so only
/// the arguments decide the style.
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_maestro"))
        .args(args)
        .env_remove("NO_COLOR")
        .env_remove("TERM")
        .output()
        .unwrap()
}

fn add_args<'a>(dir: &'a Path, extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["add", "claude-tmux", "--dir", dir.to_str().unwrap()];
    args.extend_from_slice(extra);
    args
}

/// Lines before the first blank line: the banner of rich output.
fn banner_of(stdout: &str) -> Vec<&str> {
    stdout.lines().take_while(|line| !line.is_empty()).collect()
}

/// Everything after the banner and its trailing blank line.
fn after_banner(stdout: &str) -> &str {
    let banner_len: usize = banner_of(stdout).iter().map(|l| l.len() + 1).sum();
    &stdout[banner_len + 1..]
}

/// The `CLAUDE.md` section `print claude-tmux CLAUDE.md` promises: a blank line, then the
/// template without its title, every line newline-terminated.
fn expected_claude_md_print() -> String {
    let full = template_file("CLAUDE.md");
    let start = full.find("\n## ").unwrap() + 1;
    format!("\n{}\n", full[start..].trim_end())
}

fn assert_plain(output: &Output) {
    let stdout = text(&output.stdout);
    let stderr = text(&output.stderr);
    assert!(!stdout.contains(ESC), "{stdout:?}");
    assert!(!stderr.contains(ESC), "{stderr:?}");
}

#[test]
fn piped_add_and_doctor_have_no_escape_and_no_banner() {
    let dir = TempDir::new();
    let added = run(&add_args(dir.path(), &[]));
    assert_plain(&added);
    let stdout = text(&added.stdout);
    assert!(stdout.starts_with("added: CLAUDE.md\n"), "{stdout}");

    let empty = TempDir::new();
    let output = doctor(empty.path(), None);
    assert_plain(&output);
    assert!(text(&output.stdout).starts_with("tmux: "));
}

#[test]
fn piped_add_golden_first_and_second_run() {
    let dir = TempDir::new();

    let first = text(&run(&add_args(dir.path(), &[])).stdout);
    assert_eq!(
        first,
        "added: CLAUDE.md\nadded: .claude/settings.local.json\nadded: docs/agent-teams/README.md\n"
    );

    let second = text(&run(&add_args(dir.path(), &[])).stdout);
    assert!(
        second.starts_with(
            "skipped (exists): CLAUDE.md\nskipped (exists): .claude/settings.local.json\nskipped (exists): docs/agent-teams/README.md\n"
        ),
        "{second}"
    );
    assert!(!second.contains(ESC), "{second:?}");
    // Only CLAUDE.md can look configured; settings is never inspected and
    // always keeps its manual snippet.
    assert_eq!(
        second.matches("looks already configured").count(),
        1,
        "{second}"
    );
    assert!(
        second.contains(
            "settings.local.json exists and was left unchanged. If it lacks these keys, merge:"
        ),
        "{second}"
    );
    assert!(!second.contains("--merge"), "{second}");
}

#[test]
fn no_color_and_dumb_terminal_match_piped_bytes() {
    let baseline_dir = TempDir::new();
    let baseline = run(&add_args(baseline_dir.path(), &[]));

    for (name, value) in [("NO_COLOR", "1"), ("TERM", "dumb")] {
        let dir = TempDir::new();
        let output = Command::new(env!("CARGO_BIN_EXE_maestro"))
            .args(add_args(dir.path(), &[]))
            .env(name, value)
            .output()
            .unwrap();
        assert_eq!(output.stdout, baseline.stdout, "{name}");
        assert_eq!(output.stderr, baseline.stderr, "{name}");
    }
}

#[test]
fn color_never_equals_piped_bytes() {
    let piped_dir = TempDir::new();
    let never_dir = TempDir::new();

    let piped = run(&add_args(piped_dir.path(), &[]));
    let never = run(&add_args(never_dir.path(), &["--color", "never"]));

    assert_eq!(never.stdout, piped.stdout);
    assert_eq!(never.stderr, piped.stderr);
    assert_eq!(never.status.code(), Some(0));
}

#[test]
fn color_always_add_colors_banner_summary_and_next_steps() {
    let dir = TempDir::new();

    let output = run(&add_args(dir.path(), &["--color", "always"]));

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.is_ascii(), "{stdout}");

    let banner = banner_of(&stdout);
    assert!((1..=6).contains(&banner.len()), "{banner:?}");
    assert!(
        banner.iter().all(|line| visible_len(line) <= 72),
        "{banner:?}"
    );
    assert!(
        banner
            .iter()
            .all(|line| line.starts_with("\x1b[1;33m") && line.ends_with("\x1b[0m")),
        "{banner:?}"
    );

    let rest = after_banner(&stdout);
    assert!(!rest.is_empty());
    for file in FILES {
        assert!(rest.contains(&format!("added: {file}")), "{rest}");
    }
    let escaped: Vec<&str> = rest.lines().filter(|line| line.contains(ESC)).collect();
    assert_eq!(escaped.len(), 2, "{escaped:?}");
    assert!(
        escaped
            .iter()
            .all(|line| line.starts_with("\x1b[1m") && line.ends_with("\x1b[0m")),
        "{escaped:?}"
    );
    assert!(rest.contains("\x1b[1mDone:"), "{rest:?}");
    assert!(rest.contains("\x1b[1mNext steps"), "{rest:?}");
}

#[test]
fn color_always_second_run_keeps_skipped_lines_and_print_next_steps() {
    let dir = TempDir::new();
    run(&add_args(dir.path(), &[]));

    // Default `--dir` (the current directory), so the commands are unprefixed.
    let output = Command::new(env!("CARGO_BIN_EXE_maestro"))
        .args(["add", "claude-tmux", "--color", "always"])
        .current_dir(dir.path())
        .env_remove("NO_COLOR")
        .env_remove("TERM")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.is_ascii(), "{stdout}");
    let rest = after_banner(&stdout);
    assert!(
        rest.contains("\x1b[90m    left unchanged; looks already configured\x1b[0m"),
        "{rest:?}"
    );
    assert!(rest.contains("\x1b[1mDone:"), "{rest:?}");
    assert!(rest.contains("\x1b[1mNext steps"), "{rest:?}");
    for line in rest
        .lines()
        .filter(|line| line.contains("skipped (exists):"))
    {
        assert!(!line.contains(ESC), "{line:?}");
    }
    for file in FILES {
        assert!(
            rest.contains(&format!("skipped (exists): {file}")),
            "{rest}"
        );
    }
    assert!(!rest.contains("added:"), "{rest}");
    // CLAUDE.md looks configured; settings is never inspected, so its manual
    // step stays.
    assert!(rest.contains("looks already configured"), "{rest}");
    assert!(!rest.contains("print claude-tmux CLAUDE.md"), "{rest}");
    assert!(
        rest.contains("maestro print claude-tmux .claude/settings.local.json"),
        "{rest}"
    );
    assert!(rest.contains("heck tmux with `maestro doctor`"), "{rest}");
}

/// Foreign files (no maestro section, no keys) keep the manual `print` steps.
#[test]
fn color_always_foreign_files_keep_the_print_next_steps() {
    let dir = TempDir::new();
    seed(dir.path(), "CLAUDE.md", b"# Mine\n");
    seed(dir.path(), ".claude/settings.local.json", b"{}");

    let output = Command::new(env!("CARGO_BIN_EXE_maestro"))
        .args(["add", "claude-tmux", "--color", "always"])
        .current_dir(dir.path())
        .env_remove("NO_COLOR")
        .env_remove("TERM")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    let rest = after_banner(&stdout);
    assert!(
        rest.contains("maestro print claude-tmux CLAUDE.md >> CLAUDE.md"),
        "{rest}"
    );
    assert!(
        rest.contains("maestro print claude-tmux .claude/settings.local.json"),
        "{rest}"
    );
    assert!(rest.contains("--merge"), "{rest}");
    assert_eq!(read(dir.path(), "CLAUDE.md"), b"# Mine\n");
}

#[test]
fn color_always_failure_stays_on_stderr_without_a_banner() {
    let dir = TempDir::new();
    fs::write(dir.path().join("docs"), "mine").unwrap();

    let output = run(&add_args(dir.path(), &["--color", "always"]));

    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("failed:"), "{stderr}");
    assert!(stderr.is_ascii(), "{stderr}");
    assert!(
        stderr.starts_with("\x1b[31mx failed: docs/agent-teams/README.md: "),
        "{stderr:?}"
    );
    assert!(stderr.trim_end().ends_with("\x1b[0m"), "{stderr:?}");
    let stdout = text(&output.stdout);
    assert!(!stdout.contains("failed:"), "{stdout}");
    assert!(stdout.contains("added: CLAUDE.md"), "{stdout}");
    assert_eq!(fs::read_to_string(dir.path().join("docs")).unwrap(), "mine");
}

#[test]
fn color_flag_without_or_with_a_bad_value_is_a_usage_error() {
    let cases: [&[&str]; 4] = [
        &["add", "claude-tmux", "--color"],
        &["add", "claude-tmux", "--color", "sometimes"],
        &["doctor", "--color"],
        &["doctor", "--color", "rainbow"],
    ];
    for args in cases {
        let output = run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.contains("maestro:"), "{args:?}: {stderr}");
        assert!(stderr.contains("usage:"), "{args:?}: {stderr}");
    }
}

#[cfg(unix)]
#[test]
fn doctor_color_always_keeps_prefixes_and_never_prints_the_session_variable() {
    let bin = dir_with_healthy_tmux();
    let output = doctor_command(bin.path(), Some("/private/socket,1234,0"))
        .args(["--color", "always"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.is_ascii(), "{stdout}");
    let rest = after_banner(&stdout);
    assert!(!rest.contains(ESC), "{rest:?}");
    assert!(rest.contains("tmux: found (tmux 3.4)"), "{rest}");
    assert!(rest.contains("session: inside tmux"), "{rest}");
    for fragment in ["/private/socket", "1234"] {
        assert!(!stdout.contains(fragment), "{fragment} in {stdout}");
    }
}

#[cfg(unix)]
#[test]
fn doctor_color_always_outside_a_session_suggests_starting_tmux() {
    let bin = dir_with_healthy_tmux();
    let output = doctor_command(bin.path(), None)
        .args(["--color", "always"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("Next:"), "{stdout}");
    assert!(!stdout.contains("install"), "{stdout}");
}

#[test]
fn doctor_color_always_suggests_installing_only_when_tmux_is_missing() {
    let empty = TempDir::new();
    let output = doctor_command(empty.path(), None)
        .args(["--color", "always"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = text(&output.stdout);
    let rest = after_banner(&stdout);
    assert!(
        rest.lines()
            .any(|line| line == "\x1b[31mx tmux: not found on PATH\x1b[0m"),
        "{rest:?}"
    );
    assert!(
        rest.lines()
            .any(|line| line == "- session: not inside tmux"),
        "{rest:?}"
    );
    assert!(rest.contains("\x1b[2m> hint: install tmux"), "{rest:?}");
    assert!(rest.contains("\x1b[2m> Next: install tmux"), "{rest:?}");
}

#[cfg(unix)]
#[test]
fn doctor_color_always_broken_tmux_has_no_install_advice() {
    let bin = dir_with_fake_tmux("exit 3");
    let output = doctor_command(bin.path(), None)
        .args(["--color", "always"])
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("hint: check that tmux works"), "{stdout}");
    assert!(!stdout.contains("install"), "{stdout}");
}

#[test]
fn print_claude_md_is_the_raw_section_with_a_leading_blank_line() {
    let output = run(&["print", "claude-tmux", "CLAUDE.md"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert_eq!(stdout, expected_claude_md_print());
    assert!(stdout.starts_with('\n'));
    assert!(stdout.ends_with('\n'));
}

#[test]
fn print_ignores_color_always() {
    let plain = run(&["print", "claude-tmux", "CLAUDE.md"]);
    let forced = run(&["print", "--color", "always", "claude-tmux", "CLAUDE.md"]);
    let forced_after = run(&["print", "claude-tmux", "CLAUDE.md", "--color", "always"]);

    assert_eq!(forced.status.code(), Some(0));
    assert!(forced.stderr.is_empty());
    assert!(!text(&forced.stdout).contains(ESC));
    assert_eq!(forced.stdout, plain.stdout);
    assert_eq!(forced_after.stdout, plain.stdout);

    let settings = run(&[
        "print",
        "claude-tmux",
        ".claude/settings.local.json",
        "--color",
        "always",
    ]);
    assert!(!text(&settings.stdout).contains(ESC));
}

#[test]
fn print_settings_is_the_template_json() {
    let output = run(&["print", "claude-tmux", ".claude/settings.local.json"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    let template = template_file(".claude/settings.local.json");
    assert_eq!(stdout.trim_end(), template.trim_end());
    assert!(stdout.ends_with('\n'));
    assert!(stdout.contains("teammateMode"), "{stdout}");
}

#[test]
fn print_without_or_with_a_bad_template_file_or_dir_is_a_usage_error() {
    let cases: [&[&str]; 7] = [
        &["print"],
        &["print", "nonsense"],
        &["print", "claude-tmux"],
        &["print", "claude-tmux", "nonsense"],
        // The pre-registry keywords are gone, not aliased.
        &["print", "claude-md"],
        &["print", "settings"],
        &["print", "--dir", "x", "claude-tmux", "CLAUDE.md"],
    ];
    for args in cases {
        let output = run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.contains("maestro:"), "{args:?}: {stderr}");
        assert!(stderr.contains("usage:"), "{args:?}: {stderr}");
    }
    let stderr = text(&run(&["print", "--dir", "x", "claude-tmux", "CLAUDE.md"]).stderr);
    assert!(stderr.contains("--dir is only valid with add"), "{stderr}");
}

/// Simulates `maestro print claude-tmux CLAUDE.md >> CLAUDE.md`: the existing text keeps
/// its bytes and the section lands after a blank line.
#[test]
fn appending_print_output_to_an_existing_claude_md_keeps_it_intact() {
    let dir = TempDir::new();
    let claude_md = dir.path().join("CLAUDE.md");
    let mine = "# Mine\n\nKeep this.\n";
    fs::write(&claude_md, mine).unwrap();

    let printed = run(&["print", "claude-tmux", "CLAUDE.md"]).stdout;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&claude_md)
        .unwrap();
    io::Write::write_all(&mut file, &printed).unwrap();
    drop(file);

    let result = fs::read_to_string(&claude_md).unwrap();
    assert_eq!(result, format!("{mine}{}", expected_claude_md_print()));
    assert!(result.contains("\n\n## Multi-agent"), "{result}");
}

/// With `--dir`, the Next steps name the directory; only a path with unsafe
/// characters is single-quoted, so the line still pastes into a shell.
#[test]
fn color_always_next_steps_carry_the_dir_and_quote_it_only_when_needed() {
    let cases = [
        (
            "proj",
            "maestro print claude-tmux CLAUDE.md >> proj/CLAUDE.md",
        ),
        (
            "my proj",
            "maestro print claude-tmux CLAUDE.md >> 'my proj/CLAUDE.md'",
        ),
    ];
    for (name, expected) in cases {
        let parent = TempDir::new();
        fs::create_dir(parent.path().join(name)).unwrap();
        let maestro_in_parent = |extra: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_maestro"))
                .args(["add", "claude-tmux", "--dir", name])
                .args(extra)
                .current_dir(parent.path())
                .env_remove("NO_COLOR")
                .env_remove("TERM")
                .output()
                .unwrap()
        };
        // Foreign files: our own would look configured and drop the steps.
        seed(&parent.path().join(name), "CLAUDE.md", b"# Mine\n");
        seed(
            &parent.path().join(name),
            ".claude/settings.local.json",
            b"{}",
        );

        let output = maestro_in_parent(&["--color", "always"]);

        assert_eq!(output.status.code(), Some(0), "{name}");
        let stdout = text(&output.stdout);
        assert!(stdout.contains(expected), "{name}: {stdout}");
    }
}

// ---- detection and `--merge` ---------------------------------------------

fn seed(dir: &Path, relative: &str, bytes: &[u8]) {
    let path = dir.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn read(dir: &Path, relative: &str) -> Vec<u8> {
    fs::read(dir.join(relative)).unwrap()
}

/// Every file under `dir` with its bytes, keyed by relative path.
fn tree(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let key = path.strip_prefix(root).unwrap().display().to_string();
                out.insert(key, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Output of `add` for a merge run, plain (piped) style.
fn merge(dir: &Path) -> Output {
    run(&add_args(dir, &["--merge"]))
}

fn assert_no_sentinel(output: &Output, sentinels: &[&str]) {
    for stream in [text(&output.stdout), text(&output.stderr)] {
        for sentinel in sentinels {
            assert!(!stream.contains(sentinel), "{sentinel} leaked: {stream}");
        }
    }
}

// -- detection: read-only by default --

#[test]
fn detection_never_modifies_files_in_any_mode() {
    let variants: [(&[u8], &[u8]); 4] = [
        (b"# Mine\n", b"{}"),
        (b"\xff\xfe bad utf8", b"not json"),
        (b"", b"[1, 2]"),
        (b"# Mine\n", br#"{"teammateMode":"auto"}"#),
    ];
    for (claude_md, settings) in variants {
        for extra in [
            &[][..],
            &["--color", "always"][..],
            &["--color", "never"][..],
        ] {
            let dir = TempDir::new();
            seed(dir.path(), "CLAUDE.md", claude_md);
            seed(dir.path(), SETTINGS, settings);
            // A timestamp in the past makes any rewrite visible.
            let past =
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
            for file in ["CLAUDE.md", SETTINGS] {
                let handle = fs::OpenOptions::new()
                    .write(true)
                    .open(dir.path().join(file))
                    .unwrap();
                handle.set_modified(past).unwrap();
            }

            let output = run(&add_args(dir.path(), extra));

            assert_eq!(output.status.code(), Some(0), "{extra:?}");
            assert_eq!(read(dir.path(), "CLAUDE.md"), claude_md);
            assert_eq!(read(dir.path(), SETTINGS), settings);
            for file in ["CLAUDE.md", SETTINGS] {
                let modified = fs::metadata(dir.path().join(file))
                    .unwrap()
                    .modified()
                    .unwrap();
                assert_eq!(modified, past, "{file} was touched");
            }
        }
    }
}

#[test]
fn plain_second_run_on_own_files_says_they_look_configured() {
    let dir = TempDir::new();
    run(&add_args(dir.path(), &[]));

    let second = text(&run(&add_args(dir.path(), &[])).stdout);

    assert!(
        second.starts_with(
            "skipped (exists): CLAUDE.md\nskipped (exists): .claude/settings.local.json\nskipped (exists): docs/agent-teams/README.md\n"
        ),
        "{second}"
    );
    assert_eq!(
        second.matches("looks already configured").count(),
        1,
        "{second}"
    );
    assert!(
        !second.contains("CLAUDE.md exists and was left unchanged"),
        "{second}"
    );
    assert!(!second.contains("--merge"), "{second}");
}

#[test]
fn plain_foreign_files_keep_the_legacy_nag_unchanged() {
    let dir = TempDir::new();
    seed(dir.path(), "CLAUDE.md", b"# Mine\n");
    seed(dir.path(), SETTINGS, b"{}");

    let output = run(&add_args(dir.path(), &[]));

    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("skipped (exists): CLAUDE.md\n"), "{stdout}");
    assert!(
        stdout.contains("CLAUDE.md exists and was left unchanged. If it lacks this, add:"),
        "{stdout}"
    );
    assert!(
        stdout.contains(".claude/settings.local.json exists and was left unchanged. If it lacks these keys, merge:"),
        "{stdout}"
    );
    // Plain non-merge output stays byte-identical to the legacy text: no tip.
    assert!(!stdout.contains("--merge"), "{stdout}");
    assert!(!stdout.contains("looks already configured"), "{stdout}");
}

#[test]
fn rich_configured_claude_md_drops_only_its_print_step() {
    let dir = TempDir::new();
    seed(
        dir.path(),
        "CLAUDE.md",
        format!("# Mine\n\n{}\nbody\n", heading()).as_bytes(),
    );
    seed(
        dir.path(),
        SETTINGS,
        br#"{"teammateMode":"tmux","env":{"CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS":"1","X":"y"},"z":1}"#,
    );

    let output = run(&add_args(dir.path(), &["--color", "always"]));

    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    let rest = after_banner(&stdout);
    assert!(rest.contains("looks already configured"), "{rest}");
    assert!(!rest.contains("print claude-tmux CLAUDE.md"), "{rest}");
    assert!(
        rest.contains("maestro print claude-tmux .claude/settings.local.json"),
        "{rest}"
    );
    assert!(rest.contains("heck tmux with `maestro doctor`"), "{rest}");
}

/// Hedged detection: anything short of the exact heading line or exact values
/// is not "configured", so the manual steps stay.
#[test]
fn near_misses_are_not_configured() {
    let heading = heading();
    let claude_variants = [
        format!("  {heading}\n"),
        format!("{heading} extra\n"),
        format!("```\n{heading}\n```\n"),
        format!("x{heading}\n"),
    ];
    for content in claude_variants {
        let dir = TempDir::new();
        seed(dir.path(), "CLAUDE.md", content.as_bytes());
        let stdout = text(&run(&add_args(dir.path(), &[])).stdout);
        assert!(
            stdout.contains("CLAUDE.md exists and was left unchanged"),
            "{content:?}: {stdout}"
        );
    }
}

#[test]
fn unknown_files_are_treated_as_missing_for_output_and_left_alone() {
    let too_big = vec![b'a'; 1024 * 1024 + 1];
    let cases: [(&[u8], &[u8]); 3] = [
        (b"\xff\xfe\xfd", b"\xff"),
        (&too_big, b"{\"broken\": "),
        (b"# ok\n", b"[1, 2, 3]"),
    ];
    for (claude_md, settings) in cases {
        let dir = TempDir::new();
        seed(dir.path(), "CLAUDE.md", claude_md);
        seed(dir.path(), SETTINGS, settings);

        let output = run(&add_args(dir.path(), &[]));

        assert_eq!(output.status.code(), Some(0));
        let stdout = text(&output.stdout);
        assert!(!stdout.contains("looks already configured"), "{stdout}");
        assert_eq!(read(dir.path(), "CLAUDE.md"), claude_md);
        assert_eq!(read(dir.path(), SETTINGS), settings);
    }
}

/// A heading that sits beyond the 1 MiB read cap cannot be seen; `--merge`
/// must not guess and append a second copy.
#[test]
fn merge_leaves_unknown_files_untouched() {
    let mut big = vec![b'a'; 1024 * 1024];
    big.extend_from_slice(format!("\n{}\n", heading()).as_bytes());
    let cases: [(&[u8], &[u8]); 3] = [
        (&big, b"not json"),
        (b"\xff\xfe\xfd", b"[1]"),
        (b"\xc3\x28", b"{\"a\": 1,}"),
    ];
    for (claude_md, settings) in cases {
        let dir = TempDir::new();
        seed(dir.path(), "CLAUDE.md", claude_md);
        seed(dir.path(), SETTINGS, settings);

        let output = merge(dir.path());

        assert_eq!(output.status.code(), Some(0));
        assert_eq!(read(dir.path(), "CLAUDE.md"), claude_md);
        assert_eq!(read(dir.path(), SETTINGS), settings);
        let stdout = text(&output.stdout);
        assert!(stdout.contains("manual: CLAUDE.md:"), "{stdout}");
        assert!(
            stdout.contains("skipped (exists): .claude/settings.local.json\n"),
            "{stdout}"
        );
        assert!(
            !stdout.contains("appended:") && !stdout.contains("merged:"),
            "{stdout}"
        );
    }
}

// -- --merge: CLAUDE.md --

#[test]
fn merge_appends_the_section_and_keeps_every_existing_byte() {
    let dir = TempDir::new();
    let mine = "# Mine\n\nKeep this.\n";
    seed(dir.path(), "CLAUDE.md", mine.as_bytes());

    let output = merge(dir.path());

    assert_eq!(output.status.code(), Some(0));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("appended: CLAUDE.md\n"), "{stdout}");
    let result = text(&read(dir.path(), "CLAUDE.md"));
    assert_eq!(result, format!("{mine}{}", expected_claude_md_print()));
    assert_eq!(result.matches(&heading()).count(), 1);
}

#[test]
fn merge_claude_md_is_idempotent() {
    let dir = TempDir::new();
    seed(dir.path(), "CLAUDE.md", b"# Mine\n");
    merge(dir.path());
    let after_first = tree(dir.path());

    let second = merge(dir.path());

    assert_eq!(second.status.code(), Some(0));
    let stdout = text(&second.stdout);
    assert!(stdout.contains("unchanged: CLAUDE.md\n"), "{stdout}");
    assert!(!stdout.contains("appended:"), "{stdout}");
    assert_eq!(tree(dir.path()), after_first);
}

/// (existing bytes, separator the append must add before the section)
#[test]
fn merge_claude_md_separators_and_line_endings() {
    let section_lf = expected_claude_md_print(); // "\n" + section + "\n"
    let section = section_lf.trim_start_matches('\n');
    let crlf_section = section.replace('\n', "\r\n");
    let cases: Vec<(Vec<u8>, Vec<u8>)> = vec![
        (b"".to_vec(), section.as_bytes().to_vec()),
        (b"abc".to_vec(), format!("\n\n{section}").into_bytes()),
        (b"abc\n".to_vec(), format!("\n{section}").into_bytes()),
        (b"abc\n\n".to_vec(), section.as_bytes().to_vec()),
        (
            b"abc\r\n".to_vec(),
            format!("\r\n{crlf_section}").into_bytes(),
        ),
        (b"a\r\nb\n".to_vec(), format!("\n{section}").into_bytes()),
        (
            b"\xef\xbb\xbf# bom\n".to_vec(),
            format!("\n{section}").into_bytes(),
        ),
    ];
    for (existing, suffix) in cases {
        let dir = TempDir::new();
        seed(dir.path(), "CLAUDE.md", &existing);

        let output = merge(dir.path());

        assert_eq!(output.status.code(), Some(0), "{existing:?}");
        let mut expected = existing.clone();
        expected.extend_from_slice(&suffix);
        assert_eq!(read(dir.path(), "CLAUDE.md"), expected, "{existing:?}");
        // Second run changes nothing.
        let before = read(dir.path(), "CLAUDE.md");
        merge(dir.path());
        assert_eq!(read(dir.path(), "CLAUDE.md"), before, "{existing:?}");
    }
}

// -- --merge: whole runs --

#[test]
fn merge_on_a_fresh_dir_equals_a_plain_add() {
    let plain_dir = TempDir::new();
    let merge_dir = TempDir::new();

    let plain = run(&add_args(plain_dir.path(), &[]));
    let merged = merge(merge_dir.path());

    assert_eq!(merged.stdout, plain.stdout);
    assert_eq!(merged.stderr, plain.stderr);
    assert_eq!(tree(merge_dir.path()), tree(plain_dir.path()));
}

#[test]
fn merge_never_touches_the_docs_readme() {
    let dir = TempDir::new();
    seed(dir.path(), "docs/agent-teams/README.md", b"mine");

    let output = merge(dir.path());

    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stdout).contains("skipped (exists): docs/agent-teams/README.md"));
    assert_eq!(read(dir.path(), "docs/agent-teams/README.md"), b"mine");
}

#[test]
fn merge_still_fails_with_exit_1_when_a_file_cannot_be_written() {
    let dir = TempDir::new();
    fs::write(dir.path().join("docs"), "mine").unwrap();
    seed(dir.path(), "CLAUDE.md", b"# Mine\n");

    let output = merge(dir.path());

    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("failed:"));
    assert!(text(&output.stdout).contains("appended: CLAUDE.md"));
    assert_eq!(fs::read_to_string(dir.path().join("docs")).unwrap(), "mine");
}

#[test]
fn merge_rich_summary_counts_and_stays_truthful() {
    let dir = TempDir::new();
    seed(dir.path(), "CLAUDE.md", b"# Mine\n");
    seed(dir.path(), SETTINGS, br#"{"model":"x"}"#);

    let output = run(&add_args(dir.path(), &["--merge", "--color", "always"]));

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.is_ascii(), "{stdout}");
    let rest = after_banner(&stdout);
    assert!(rest.contains("\x1b[1mDone:"), "{rest:?}");
    assert!(rest.contains("\x1b[1mNext steps"), "{rest:?}");
    assert!(
        rest.contains("\x1b[90m    maestro section added"),
        "{rest:?}"
    );
    assert!(
        rest.contains("\x1b[90m    left unchanged\x1b[0m"),
        "{rest:?}"
    );
    assert!(rest.contains("appended: CLAUDE.md"), "{rest}");
    assert!(
        rest.contains("skipped (exists): .claude/settings.local.json"),
        "{rest}"
    );
    assert!(rest.contains("1 appended"), "{rest}");
    assert!(!rest.contains("merged"), "{rest}");
    assert!(rest.contains("Nothing was overwritten."), "{rest}");
    assert!(
        rest.contains("maestro print claude-tmux .claude/settings.local.json"),
        "{rest}"
    );
    // Lines that embed the (long) temp dir are exempt from the width bound.
    let dir_text = dir.path().to_str().unwrap();
    for line in rest.lines().filter(|line| !line.contains(dir_text)) {
        assert!(visible_len(line) <= 72, "{line:?}");
    }
}

#[test]
fn merge_color_never_and_no_color_match_piped_bytes() {
    let setup = |dir: &Path| {
        seed(dir, "CLAUDE.md", b"# Mine\n");
        seed(dir, SETTINGS, br#"{"teammateMode":"auto"}"#);
    };
    let baseline_dir = TempDir::new();
    setup(baseline_dir.path());
    let baseline = merge(baseline_dir.path());

    let never_dir = TempDir::new();
    setup(never_dir.path());
    let never = run(&add_args(
        never_dir.path(),
        &["--merge", "--color", "never"],
    ));
    assert_eq!(never.stdout, baseline.stdout);
    assert_eq!(never.stderr, baseline.stderr);

    for (name, value) in [("NO_COLOR", "1"), ("TERM", "dumb")] {
        let dir = TempDir::new();
        setup(dir.path());
        let output = Command::new(env!("CARGO_BIN_EXE_maestro"))
            .args(add_args(dir.path(), &["--merge"]))
            .env(name, value)
            .output()
            .unwrap();
        assert_eq!(output.stdout, baseline.stdout, "{name}");
        assert_eq!(output.stderr, baseline.stderr, "{name}");
    }
}

// -- usage --

#[test]
fn merge_flag_is_only_valid_once_and_only_with_add() {
    let cases: [&[&str]; 5] = [
        &["doctor", "--merge"],
        &["print", "--merge", "claude-tmux", "CLAUDE.md"],
        &["add", "claude-tmux", "--merge", "--merge"],
        &["add", "claude-tmux", "--merg"],
        &["add", "claude-tmux", "--merge-settings"],
    ];
    for args in cases {
        let dir_before = TempDir::new();
        let output = run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.starts_with("maestro:"), "{args:?}: {stderr}");
        assert!(stderr.contains("usage:"), "{args:?}: {stderr}");
        assert!(tree(dir_before.path()).is_empty());
    }
}

#[test]
fn merge_flag_works_in_any_position() {
    let positions: [Vec<&str>; 3] = [
        vec!["add", "claude-tmux", "--merge", "--dir", "D"],
        vec!["add", "claude-tmux", "--dir", "D", "--merge"],
        vec!["add", "--merge", "claude-tmux", "--dir", "D"],
    ];
    for template in positions {
        let dir = TempDir::new();
        seed(dir.path(), "CLAUDE.md", b"# Mine\n");
        let args: Vec<&str> = template
            .iter()
            .map(|a| {
                if *a == "D" {
                    dir.path().to_str().unwrap()
                } else {
                    *a
                }
            })
            .collect();

        let output = run(&args);

        assert_eq!(output.status.code(), Some(0), "{template:?}");
        assert!(
            text(&output.stdout).contains("appended: CLAUDE.md"),
            "{template:?}"
        );
    }
}

// -- pointer contract, 1 MiB boundary, .gitignore hint --

const MIB: usize = 1024 * 1024;

#[test]
fn fresh_add_writes_the_pointer_section_and_no_at_sign() {
    let dir = TempDir::new();

    run(&add_args(dir.path(), &[]));

    let claude_md = text(&read(dir.path(), "CLAUDE.md"));
    assert_eq!(claude_md, template_file("CLAUDE.md"));
    assert_eq!(
        heading(),
        "## Multi-agent orchestration (Claude Code agent teams + tmux)"
    );
    assert!(
        claude_md.starts_with(&format!("# Project Instructions\n\n{}\n", heading())),
        "{claude_md}"
    );
    assert!(
        claude_md.contains("docs/agent-teams/README.md"),
        "{claude_md}"
    );
    assert!(!claude_md.contains('@'), "{claude_md}");
    let readme = text(&read(dir.path(), "docs/agent-teams/README.md"));
    assert!(
        readme.contains("maestro print claude-tmux .claude/settings.local.json"),
        "{readme}"
    );
    assert!(readme.contains("teammateMode"), "{readme}");
    assert!(
        readme.contains("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS"),
        "{readme}"
    );
}

/// `--merge` must keep the file at or under 1 MiB. Each case is the last bytes
/// of the existing file and the separator+section that the append adds.
#[test]
fn merge_append_fits_at_exactly_1_mib_and_is_refused_one_byte_over() {
    let section = expected_claude_md_print()
        .trim_start_matches('\n')
        .to_owned();
    let crlf = section.replace('\n', "\r\n");
    let cases: [(&str, String); 3] = [
        ("\n\n", section.clone()),
        ("x", format!("\n\n{section}")),
        ("\r\n", format!("\r\n{crlf}")),
    ];
    for (tail, suffix) in cases {
        let fill = |extra: usize| {
            let mut bytes = vec![b'a'; MIB - suffix.len() - tail.len() + extra];
            bytes.extend_from_slice(tail.as_bytes());
            bytes
        };

        let fits = TempDir::new();
        let existing = fill(0);
        seed(fits.path(), "CLAUDE.md", &existing);
        let output = merge(fits.path());
        assert_eq!(output.status.code(), Some(0), "{tail:?}");
        assert!(
            text(&output.stdout).contains("appended: CLAUDE.md\n"),
            "{tail:?}"
        );
        let after = read(fits.path(), "CLAUDE.md");
        assert_eq!(after.len(), MIB, "{tail:?}");
        assert!(after.starts_with(&existing), "{tail:?}");
        // A file of exactly 1 MiB is still readable: the second run is a no-op.
        let second = merge(fits.path());
        assert!(
            text(&second.stdout).contains("unchanged: CLAUDE.md\n"),
            "{tail:?}"
        );
        assert_eq!(read(fits.path(), "CLAUDE.md"), after, "{tail:?}");

        let over = TempDir::new();
        let existing = fill(1);
        seed(over.path(), "CLAUDE.md", &existing);
        let output = merge(over.path());
        assert_eq!(output.status.code(), Some(0), "{tail:?}");
        let stdout = text(&output.stdout);
        assert!(
            stdout.contains("manual: CLAUDE.md: would be larger than 1 MiB after appending"),
            "{tail:?}: {stdout}"
        );
        assert!(!stdout.contains("appended:"), "{tail:?}: {stdout}");
        assert_eq!(read(over.path(), "CLAUDE.md"), existing, "{tail:?}");
    }
}

const GITIGNORE_STEP: &str = "add .claude/settings.local.json to .gitignore";

#[test]
fn rich_gitignore_step_only_when_settings_was_added() {
    let rich = ["--color", "always"];

    let fresh = TempDir::new();
    let first = text(&run(&add_args(fresh.path(), &rich)).stdout);
    let rest = after_banner(&first);
    let ignore = rest
        .find(GITIGNORE_STEP)
        .unwrap_or_else(|| panic!("{rest}"));
    let doctor = rest
        .find("maestro doctor")
        .unwrap_or_else(|| panic!("{rest}"));
    assert!(ignore < doctor, "{rest}");

    // Second run: settings already exists, nothing was added.
    let second = text(&run(&add_args(fresh.path(), &rich)).stdout);
    assert!(!second.contains(".gitignore"), "{second}");

    // A pre-existing settings file is skipped, so no hint either.
    let existing = TempDir::new();
    seed(existing.path(), SETTINGS, b"{}");
    let out = text(&run(&add_args(existing.path(), &rich)).stdout);
    assert!(!out.contains(".gitignore"), "{out}");

    // Plain output never carries next steps of this kind.
    let plain = TempDir::new();
    let out = text(&run(&add_args(plain.path(), &[])).stdout);
    assert!(!out.contains(".gitignore"), "{out}");
}

#[test]
fn an_existing_settings_file_is_never_modified_in_any_mode() {
    let shapes: [&[u8]; 5] = [
        b"",
        b"{}",
        br#"{"teammateMode":"tmux","env":{"CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS":"1"}}"#,
        b"// comment\n{\"a\":1,\"a\":2,}",
        b"\xff\xfe not utf-8",
    ];
    let modes: [&[&str]; 4] = [
        &[],
        &["--merge"],
        &["--color", "always"],
        &["--merge", "--color", "always"],
    ];
    for shape in shapes {
        for extra in modes {
            let dir = TempDir::new();
            seed(dir.path(), SETTINGS, shape);

            let output = run(&add_args(dir.path(), extra));

            assert_eq!(output.status.code(), Some(0), "{shape:?} {extra:?}");
            let stdout = text(&output.stdout);
            assert!(
                stdout.contains("skipped (exists): .claude/settings.local.json"),
                "{stdout}"
            );
            assert!(
                stdout.contains("maestro print claude-tmux .claude/settings.local.json")
                    || !extra.contains(&"--color"),
                "{stdout}"
            );
            assert!(
                !stdout.contains("merged") && !stdout.contains("conflict"),
                "{stdout}"
            );
            assert_eq!(read(dir.path(), SETTINGS), shape, "{extra:?}");
        }
    }
}

// -- privacy: file contents never reach the output --

#[test]
fn file_contents_and_values_never_reach_stdout_or_stderr() {
    const CONTENT: &str = "SENTINEL_CONTENT_7f3a";
    const VALUE: &str = "SENTINEL_VALUE_2b8e";
    let big = format!("{CONTENT}{}", "a".repeat(1024 * 1024));
    let fixtures: Vec<(Vec<u8>, Vec<u8>)> = vec![
        // Missing heading, conflicting value, secret key.
        (
            format!("# {CONTENT}\n").into_bytes(),
            format!(r#"{{"secret":"{CONTENT}","teammateMode":"{VALUE}"}}"#).into_bytes(),
        ),
        (
            format!("{}\n{CONTENT}\n", heading()).into_bytes(),
            format!(r#"{{"teammateMode":"tmux","env":{{"CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS":"{VALUE}"}}}}"#)
                .into_bytes(),
        ),
        // Broken JSON, comments, duplicate keys, invalid UTF-8, too big.
        (
            CONTENT.as_bytes().to_vec(),
            format!(r#"{{"a": "{CONTENT}", "#).into_bytes(),
        ),
        (
            big.into_bytes(),
            format!("// {CONTENT}\n{{}}").into_bytes(),
        ),
        (
            [b"\xff".as_slice(), CONTENT.as_bytes()].concat(),
            format!(r#"{{"k":"{CONTENT}","k":"{VALUE}"}}"#).into_bytes(),
        ),
        (
            b"x".to_vec(),
            [CONTENT.as_bytes(), b"\xff"].concat(),
        ),
    ];
    let modes: [&[&str]; 4] = [
        &[],
        &["--merge"],
        &["--color", "always"],
        &["--merge", "--color", "always"],
    ];
    for (claude_md, settings) in &fixtures {
        for extra in modes {
            let dir = TempDir::new();
            seed(dir.path(), "CLAUDE.md", claude_md);
            seed(dir.path(), SETTINGS, settings);

            let output = run(&add_args(dir.path(), extra));

            assert_eq!(output.status.code(), Some(0), "{extra:?}");
            assert_no_sentinel(&output, &[CONTENT, VALUE]);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_read_only_directory_failure_never_leaks_contents() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    seed(dir.path(), SETTINGS, br#"{"secret":"SENTINEL_RO_91c4"}"#);
    let claude_dir = dir.path().join(".claude");
    fs::set_permissions(&claude_dir, fs::Permissions::from_mode(0o555)).unwrap();

    let output = merge(dir.path());

    fs::set_permissions(&claude_dir, fs::Permissions::from_mode(0o755)).unwrap();
    // Root ignores directory permissions; the invariant still holds either way.
    assert_no_sentinel(&output, &["SENTINEL_RO_91c4"]);
    assert!(matches!(output.status.code(), Some(0) | Some(1)));
    assert!(fs::read_dir(&claude_dir).unwrap().count() <= 1 || output.status.code() == Some(0));
}

#[test]
fn temp_dir_removes_itself_and_its_contents() {
    let dir = TempDir::new();
    let path = dir.path().to_path_buf();
    dir.seed("a/b.txt", b"x");
    assert!(path.join("a/b.txt").is_file());
    drop(dir);
    assert!(!path.exists());
}

/// `failed:` goes to stderr but must read as part of the file list, so it sits
/// between the file lines and the summary when both streams share a terminal.
#[cfg(unix)]
#[test]
fn rich_failures_appear_between_the_file_lines_and_the_summary() {
    let dir = TempDir::new();
    fs::write(dir.path().join("docs"), "mine").unwrap();
    let script = format!(
        "'{}' add claude-tmux --color always --dir '{}' 2>&1",
        env!("CARGO_BIN_EXE_maestro"),
        dir.path().display()
    );

    let output = Command::new("sh").args(["-c", &script]).output().unwrap();

    let text = text(&output.stdout);
    let position = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle:?} missing from:\n{text}"))
    };
    let added = position("added: .claude/settings.local.json");
    let failed = position("failed: docs/agent-teams/README.md");
    let summary = position("Done:");
    assert!(added < failed && failed < summary, "{text}");
}

#[test]
fn print_emits_every_template_file_and_only_the_merge_doc_is_reshaped() {
    for file in FILES {
        let output = run(&["print", "claude-tmux", file]);
        assert_eq!(output.status.code(), Some(0), "{file}");
        assert!(output.stderr.is_empty(), "{file}");
        if file == "CLAUDE.md" {
            assert_eq!(text(&output.stdout), expected_claude_md_print());
        } else {
            assert_eq!(text(&output.stdout), template_file(file), "{file}");
        }
    }
}

#[test]
fn an_unknown_print_file_lists_the_files_to_choose_from() {
    let output = run(&["print", "claude-tmux", "README.md"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = text(&output.stderr);
    assert!(
        stderr.starts_with(
            "maestro: unknown file for claude-tmux: README.md (files: CLAUDE.md, .claude/settings.local.json, docs/agent-teams/README.md)\n"
        ),
        "{stderr}"
    );
}

/// The hints maestro prints must be runnable as written.
#[test]
fn every_printed_hint_command_parses_and_runs() {
    let dir = TempDir::new();
    dir.seed("CLAUDE.md", b"# Mine\n");
    dir.seed(SETTINGS, b"{}\n");
    let output = run(&add_args(dir.path(), &["--color", "always"]));
    let stdout = text(&output.stdout);

    let hints: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.trim().strip_prefix("maestro print "))
        .collect();
    assert_eq!(hints.len(), 2, "{stdout}");
    for hint in hints {
        let words: Vec<&str> = hint.split_whitespace().take(2).collect();
        let printed = run(&["print", words[0], words[1]]);
        assert_eq!(printed.status.code(), Some(0), "{hint}");
        assert!(!printed.stdout.is_empty(), "{hint}");
    }
}
