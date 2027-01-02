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

// ---- rich output, `--color` and `print` ----------------------------------

const ESC: char = '\x1b';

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

fn template_file(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("templates/claude-tmux")
        .join(relative);
    fs::read_to_string(path).unwrap()
}

/// The `CLAUDE.md` section `print claude-md` promises: a blank line, then the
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
fn color_always_add_has_banner_and_escape_only_on_banner() {
    let dir = TempDir::new();

    let output = run(&add_args(dir.path(), &["--color", "always"]));

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.is_ascii(), "{stdout}");

    let banner = banner_of(&stdout);
    assert!((1..=6).contains(&banner.len()), "{banner:?}");
    assert!(
        banner.iter().all(|line| line.len() <= 72 + 16),
        "{banner:?}"
    );
    assert!(stdout.contains(ESC), "banner should carry color");
    assert!(banner.iter().any(|line| line.contains(ESC)));

    let rest = after_banner(&stdout);
    assert!(!rest.contains(ESC), "{rest:?}");
    assert!(!rest.is_empty());
    for file in FILES {
        assert!(rest.contains(&format!("added: {file}")), "{rest}");
    }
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
    assert!(!rest.contains(ESC), "{rest:?}");
    for file in FILES {
        assert!(
            rest.contains(&format!("skipped (exists): {file}")),
            "{rest}"
        );
    }
    assert!(!rest.contains("added:"), "{rest}");
    assert!(
        rest.contains("maestro print claude-md >> CLAUDE.md"),
        "{rest}"
    );
    assert!(rest.contains("maestro print settings"), "{rest}");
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
    assert!(!stderr.contains(ESC), "{stderr:?}");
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
    assert!(!rest.contains(ESC), "{rest:?}");
    assert!(rest.contains("tmux: not found on PATH"), "{rest}");
    assert!(rest.contains("hint: install tmux"), "{rest}");
    assert!(rest.contains("Next: install tmux"), "{rest}");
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
    let output = run(&["print", "claude-md"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert_eq!(stdout, expected_claude_md_print());
    assert!(stdout.starts_with('\n'));
    assert!(stdout.ends_with('\n'));
}

#[test]
fn print_ignores_color_always() {
    let plain = run(&["print", "claude-md"]);
    let forced = run(&["print", "--color", "always", "claude-md"]);
    let forced_after = run(&["print", "claude-md", "--color", "always"]);

    assert_eq!(forced.status.code(), Some(0));
    assert!(forced.stderr.is_empty());
    assert!(!text(&forced.stdout).contains(ESC));
    assert_eq!(forced.stdout, plain.stdout);
    assert_eq!(forced_after.stdout, plain.stdout);

    let settings = run(&["print", "settings", "--color", "always"]);
    assert!(!text(&settings.stdout).contains(ESC));
}

#[test]
fn print_settings_is_the_template_json() {
    let output = run(&["print", "settings"]);

    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    let template = template_file(".claude/settings.local.json");
    assert_eq!(stdout.trim_end(), template.trim_end());
    assert!(stdout.ends_with('\n'));
    assert!(stdout.contains("teammateMode"), "{stdout}");
}

#[test]
fn print_without_or_with_a_bad_target_or_dir_is_a_usage_error() {
    let cases: [&[&str]; 3] = [
        &["print"],
        &["print", "nonsense"],
        &["print", "--dir", "x", "claude-md"],
    ];
    for args in cases {
        let output = run(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.contains("maestro:"), "{args:?}: {stderr}");
        assert!(stderr.contains("usage:"), "{args:?}: {stderr}");
    }
    let stderr = text(&run(&["print", "--dir", "x", "claude-md"]).stderr);
    assert!(stderr.contains("--dir is only valid with add"), "{stderr}");
}

/// Simulates `maestro print claude-md >> CLAUDE.md`: the existing text keeps
/// its bytes and the section lands after a blank line.
#[test]
fn appending_print_output_to_an_existing_claude_md_keeps_it_intact() {
    let dir = TempDir::new();
    let claude_md = dir.path().join("CLAUDE.md");
    let mine = "# Mine\n\nKeep this.\n";
    fs::write(&claude_md, mine).unwrap();

    let printed = run(&["print", "claude-md"]).stdout;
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
        ("proj", "maestro print claude-md >> proj/CLAUDE.md"),
        ("my proj", "maestro print claude-md >> 'my proj/CLAUDE.md'"),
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
        maestro_in_parent(&[]);

        let output = maestro_in_parent(&["--color", "always"]);

        assert_eq!(output.status.code(), Some(0), "{name}");
        let stdout = text(&output.stdout);
        assert!(stdout.contains(expected), "{name}: {stdout}");
    }
}
