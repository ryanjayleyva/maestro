//! Turns install results into the text maestro prints. Does no I/O.
//!
//! Nothing here ever sees the contents of a user's file: outcomes carry only
//! fixed reasons.

use crate::cli::PrintTarget;
use crate::install::{FileResult, Outcome};
use crate::style::{Glyph, Style};
use crate::template::{self, CLAUDE_MD, SETTINGS, TemplateFile};
use std::path::{Path, PathBuf};

/// Lines to print, without trailing newlines.
#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
    /// How many `stdout` lines to print before `stderr`, so that on a shared
    /// terminal `failed:` lines sit next to the file lines and not after the
    /// summary. Plain output keeps its order: all of stdout, then stderr.
    pub stdout_head: usize,
}

/// One line per file, in result order. Plain output ends with the snippets to
/// add by hand for a file that still needs it; rich output ends with a summary
/// and numbered next steps instead. `dir` is the `--dir` value as given, used
/// to make the rich commands copy-pasteable.
pub fn render(results: &[FileResult], style: &Style, dir: &Path) -> Report {
    render_with(results, style, dir, template::FILES)
}

/// The lines `maestro print` emits: raw template text, never decorated.
pub fn render_print(target: &PrintTarget) -> Vec<String> {
    match target {
        // The blank first line keeps `>> CLAUDE.md` from gluing onto the last line.
        PrintTarget::ClaudeMd => std::iter::once("")
            .chain(template::claude_md_section().lines())
            .map(str::to_owned)
            .collect(),
        PrintTarget::Settings => template::settings_json()
            .lines()
            .map(str::to_owned)
            .collect(),
    }
}

fn render_with(
    results: &[FileResult],
    style: &Style,
    dir: &Path,
    files: &[TemplateFile],
) -> Report {
    if style.rich {
        render_rich(results, style, dir)
    } else {
        render_plain(results, files)
    }
}

/// Control characters (say ESC in a directory name) must not reach a terminal.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn failed_text(error: &std::io::Error) -> String {
    clean(&error.to_string())
}

fn render_plain(results: &[FileResult], files: &[TemplateFile]) -> Report {
    let mut report = Report {
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_head: 0,
    };
    for result in results {
        let path = result.path;
        match &result.outcome {
            Outcome::Added => report.stdout.push(format!("added: {path}")),
            Outcome::Skipped { .. } => report.stdout.push(format!("skipped (exists): {path}")),
            Outcome::Appended => report.stdout.push(format!("appended: {path}")),
            Outcome::Unchanged => report.stdout.push(format!("unchanged: {path}")),
            Outcome::Manual(reason) => report
                .stdout
                .push(format!("manual: {path}: {reason}; left unchanged")),
            Outcome::Failed(error) => report
                .stderr
                .push(format!("failed: {path}: {}", failed_text(error))),
        }
    }
    let mut last_was_note = false;
    for result in results {
        let path = result.path;
        let mut is_note = false;
        match &result.outcome {
            Outcome::Skipped { configured: true } => {
                // Consecutive notes stay together under one blank line.
                if !last_was_note {
                    report.stdout.push(String::new());
                }
                report.stdout.push(format!(
                    "{path} exists and looks already configured; left unchanged."
                ));
                is_note = true;
            }
            Outcome::Skipped { configured: false } | Outcome::Manual(_) => {
                if let Some((lead_in, snippet)) = snippet(path, files) {
                    report.stdout.push(String::new());
                    report
                        .stdout
                        .push(format!("{path} exists and was left unchanged. {lead_in}"));
                    report.stdout.push(String::new());
                    report.stdout.extend(snippet.lines().map(str::to_owned));
                }
            }
            _ => {}
        }
        last_was_note = is_note;
    }
    let remaining = results
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::Manual(_)))
        .count();
    if remaining > 0 {
        report.stdout.push(String::new());
        report.stdout.push(format!(
            "manual steps remain: {remaining} file(s) (see above)"
        ));
    }
    report.stdout_head = report.stdout.len();
    report
}

/// Lead-in and body, taken from the template's own file so the text is not duplicated here.
fn snippet<'a>(path: &str, files: &'a [TemplateFile]) -> Option<(&'static str, &'a str)> {
    let contents = files.iter().find(|f| f.path == path)?.contents;
    match path {
        // Drop the top-level title: the user's file already has its own.
        CLAUDE_MD => Some((
            "If it lacks this, add:",
            template::section_without_title(contents),
        )),
        // A whole JSON object, so pasting it would break the user's file.
        SETTINGS => Some(("If it lacks these keys, merge:", contents)),
        _ => None,
    }
}

/// What the user still has to do by hand after a run.
#[derive(Debug, PartialEq, Eq)]
enum NextStep {
    AddClaudeMdSection,
    MergeSettings,
    IgnoreSettings,
    FixFailures,
    CheckTmux,
}

/// Manual steps for files that still need them, then either the retry (when
/// something failed, so tmux is not the next concern) or the tmux check.
fn next_steps(results: &[FileResult]) -> Vec<NextStep> {
    let outcome = |path: &str| results.iter().find(|r| r.path == path).map(|r| &r.outcome);
    let mut steps = Vec::new();
    if matches!(
        outcome(CLAUDE_MD),
        Some(Outcome::Skipped { configured: false } | Outcome::Manual(_))
    ) {
        steps.push(NextStep::AddClaudeMdSection);
    }
    match outcome(SETTINGS) {
        Some(Outcome::Skipped { .. }) => steps.push(NextStep::MergeSettings),
        Some(Outcome::Added) => steps.push(NextStep::IgnoreSettings),
        _ => {}
    }
    let failed = results
        .iter()
        .any(|r| matches!(r.outcome, Outcome::Failed(_)));
    steps.push(if failed {
        NextStep::FixFailures
    } else {
        NextStep::CheckTmux
    });
    steps
}

/// `Done: 1 added, 2 skipped, 0 failed.` plus a count for each merge outcome
/// that happened. Nothing existing is ever rewritten, so the claim is constant.
fn summary(results: &[FileResult]) -> String {
    let count =
        |matches: fn(&Outcome) -> bool| results.iter().filter(|r| matches(&r.outcome)).count();
    let mut parts = vec![format!("{} added", count(|o| matches!(o, Outcome::Added)))];
    for (n, name) in [
        (count(|o| matches!(o, Outcome::Appended)), "appended"),
        (count(|o| matches!(o, Outcome::Unchanged)), "unchanged"),
        (count(|o| matches!(o, Outcome::Manual(_))), "manual"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {name}"));
        }
    }
    parts.push(format!(
        "{} skipped",
        count(|o| matches!(o, Outcome::Skipped { .. }))
    ));
    parts.push(format!(
        "{} failed",
        count(|o| matches!(o, Outcome::Failed(_)))
    ));
    format!("Done: {}. Nothing was overwritten.", parts.join(", "))
}

fn render_rich(results: &[FileResult], style: &Style, dir: &Path) -> Report {
    let mut report = Report {
        stdout: style.banner(),
        stderr: Vec::new(),
        stdout_head: 0,
    };
    for result in results {
        let path = result.path;
        let line = |glyph: Glyph, text: String| format!("{} {text}", style.glyph(glyph));
        let (glyph, headline, detail) = match &result.outcome {
            Outcome::Added => (Glyph::Added, format!("added: {path}"), None),
            Outcome::Skipped { configured } => (
                Glyph::Skipped,
                format!("skipped (exists): {path}"),
                Some(if *configured {
                    "left unchanged; looks already configured".to_owned()
                } else {
                    "left unchanged".to_owned()
                }),
            ),
            Outcome::Appended => (
                Glyph::Added,
                format!("appended: {path}"),
                Some("maestro section added at the end; existing text untouched".to_owned()),
            ),
            Outcome::Unchanged => (
                Glyph::Skipped,
                format!("unchanged: {path}"),
                Some("looks already configured; nothing to do".to_owned()),
            ),
            Outcome::Manual(reason) => (
                Glyph::Warn,
                format!("manual: {path}"),
                Some(format!("not appended ({reason}); left unchanged")),
            ),
            Outcome::Failed(error) => {
                report.stderr.push(line(
                    Glyph::Failed,
                    format!("failed: {path}: {}", failed_text(error)),
                ));
                continue;
            }
        };
        report.stdout.push(line(glyph, headline));
        report
            .stdout
            .extend(detail.map(|text| format!("    {text}")));
    }
    report.stdout_head = report.stdout.len();
    // The banner already ends with a blank line; do not stack a second one.
    if report.stdout.last().is_some_and(|line| !line.is_empty()) {
        report.stdout.push(String::new());
    }
    report.stdout.push(summary(results));
    report.stdout.push(String::new());

    let steps = next_steps(results);
    let appended = results
        .iter()
        .any(|r| matches!(r.outcome, Outcome::Appended));
    let by_hand = steps
        .iter()
        .any(|s| matches!(s, NextStep::AddClaudeMdSection | NextStep::MergeSettings));
    report.stdout.push(if by_hand && !appended {
        "Next steps (your files were left untouched)".to_owned()
    } else {
        "Next steps".to_owned()
    });
    for (number, step) in steps.iter().enumerate() {
        report.stdout.extend(step_lines(number + 1, step, dir));
    }
    if steps.contains(&NextStep::AddClaudeMdSection) {
        report.stdout.push(String::new());
        report
            .stdout
            .push("  Or let maestro append the CLAUDE.md section:".to_owned());
        report.stdout.push(format!("       {}", merge_command(dir)));
    }
    report
}

/// `maestro add claude-tmux --merge`, carrying `--dir` when it was given.
fn merge_command(dir: &Path) -> String {
    if dir == Path::new(".") {
        "maestro add claude-tmux --merge".to_owned()
    } else {
        format!(
            "maestro add claude-tmux --dir {} --merge",
            shell_word(&clean(&dir.to_string_lossy()))
        )
    }
}

fn step_lines(number: usize, step: &NextStep, dir: &Path) -> Vec<String> {
    match step {
        NextStep::AddClaudeMdSection => vec![
            format!("  {number}. Add the maestro section to CLAUDE.md:"),
            format!(
                "       maestro print claude-md >> {}",
                shell_word(&in_dir(dir, CLAUDE_MD))
            ),
        ],
        NextStep::MergeSettings => vec![
            format!(
                "  {number}. Merge these keys into {} (keep yours):",
                shell_word(&in_dir(dir, SETTINGS))
            ),
            "       maestro print settings".to_owned(),
        ],
        NextStep::IgnoreSettings => vec![format!(
            "  {number}. If it is not already ignored, add {SETTINGS} to .gitignore."
        )],
        NextStep::FixFailures => vec![
            format!("  {number}. Fix the cause above, then re-run `maestro add claude-tmux`."),
            "     Existing files are left unchanged.".to_owned(),
        ],
        NextStep::CheckTmux => {
            let text = if number == 1 {
                "Check tmux with `maestro doctor`."
            } else {
                "Then check tmux with `maestro doctor`."
            };
            vec![format!("  {number}. {text}")]
        }
    }
}

/// `path` as the user types it from where they ran maestro.
fn in_dir(dir: &Path, path: &str) -> String {
    let joined: PathBuf = if dir == Path::new(".") {
        PathBuf::from(path)
    } else {
        dir.join(path)
    };
    clean(&joined.to_string_lossy())
}

/// One POSIX shell word: bare when it is plainly safe, else single-quoted.
fn shell_word(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-'));
    if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::ManualReason;
    use crate::style::Style;
    use std::io;

    const FILES: &[TemplateFile] = &[
        TemplateFile {
            path: CLAUDE_MD,
            contents: "# Title\n\n## Section\nbody\n",
        },
        TemplateFile {
            path: SETTINGS,
            contents: "{\n  \"a\": 1\n}\n",
        },
        TemplateFile {
            path: "docs/x.md",
            contents: "docs\n",
        },
    ];

    fn result(path: &'static str, outcome: Outcome) -> FileResult {
        FileResult { path, outcome }
    }

    fn failed(path: &'static str) -> FileResult {
        result(path, Outcome::Failed(io::Error::other("boom")))
    }

    fn render_test(results: &[FileResult]) -> Report {
        render_with(results, &Style::plain(), Path::new("."), FILES)
    }

    #[test]
    fn added_line() {
        let report = render_test(&[result("docs/x.md", Outcome::Added)]);
        assert_eq!(report.stdout, ["added: docs/x.md"]);
        assert!(report.stderr.is_empty());
    }

    #[test]
    fn skipped_line() {
        let report = render_test(&[result("docs/x.md", Outcome::Skipped { configured: false })]);
        assert_eq!(report.stdout, ["skipped (exists): docs/x.md"]);
        assert!(report.stderr.is_empty());
    }

    #[test]
    fn failed_goes_to_stderr_with_path_and_error() {
        let report = render_test(&[failed("docs/x.md")]);
        assert!(report.stdout.is_empty());
        assert_eq!(report.stderr, ["failed: docs/x.md: boom"]);
    }

    #[test]
    fn mixed_results_keep_order_and_split_streams() {
        let report = render_test(&[
            result("b", Outcome::Added),
            failed("c"),
            result("a", Outcome::Skipped { configured: false }),
            result("d", Outcome::Added),
            failed("e"),
        ]);
        assert_eq!(
            report.stdout,
            ["added: b", "skipped (exists): a", "added: d"]
        );
        assert_eq!(report.stderr, ["failed: c: boom", "failed: e: boom"]);
    }

    #[test]
    fn skipped_claude_md_shows_section_without_title() {
        let report = render_test(&[result(CLAUDE_MD, Outcome::Skipped { configured: false })]);
        assert_eq!(
            report.stdout,
            [
                "skipped (exists): CLAUDE.md",
                "",
                "CLAUDE.md exists and was left unchanged. If it lacks this, add:",
                "",
                "## Section",
                "body",
            ]
        );
    }

    #[test]
    fn skipped_settings_shows_whole_file() {
        let report = render_test(&[result(SETTINGS, Outcome::Skipped { configured: false })]);
        assert_eq!(
            report.stdout,
            [
                "skipped (exists): .claude/settings.local.json",
                "",
                ".claude/settings.local.json exists and was left unchanged. If it lacks these keys, merge:",
                "",
                "{",
                "  \"a\": 1",
                "}",
            ]
        );
    }

    #[test]
    fn no_snippet_when_added_or_failed() {
        for path in [CLAUDE_MD, SETTINGS] {
            for result in [result(path, Outcome::Added), failed(path)] {
                let report = render_test(&[result]);
                assert_eq!(report.stdout.len() + report.stderr.len(), 1, "{path}");
            }
        }
    }

    #[test]
    fn only_the_skipped_file_gets_a_snippet() {
        let report = render_test(&[
            result(CLAUDE_MD, Outcome::Added),
            result(SETTINGS, Outcome::Skipped { configured: false }),
        ]);
        assert!(
            report
                .stdout
                .iter()
                .any(|l| l.contains("settings.local.json exists"))
        );
        assert!(!report.stdout.iter().any(|l| l.contains("## Section")));
    }

    #[test]
    fn both_snippets_follow_the_file_lines_in_result_order() {
        let report = render_test(&[
            result(CLAUDE_MD, Outcome::Skipped { configured: false }),
            result("docs/x.md", Outcome::Added),
            result(SETTINGS, Outcome::Skipped { configured: false }),
        ]);
        assert_eq!(
            &report.stdout[..3],
            [
                "skipped (exists): CLAUDE.md",
                "added: docs/x.md",
                "skipped (exists): .claude/settings.local.json",
            ]
        );
        let claude = report
            .stdout
            .iter()
            .position(|l| l == "## Section")
            .unwrap();
        let settings = report.stdout.iter().position(|l| l == "{").unwrap();
        assert!(3 < claude && claude < settings);
    }

    #[test]
    fn skipped_file_without_a_snippet_prints_only_its_line() {
        let report = render_test(&[result("docs/x.md", Outcome::Skipped { configured: false })]);
        assert_eq!(report.stdout.len(), 1);
    }

    #[test]
    fn claude_md_without_a_section_uses_the_whole_file() {
        let files = [TemplateFile {
            path: CLAUDE_MD,
            contents: "plain\n",
        }];
        let report = render_with(
            &[result(CLAUDE_MD, Outcome::Skipped { configured: false })],
            &Style::plain(),
            Path::new("."),
            &files,
        );
        assert_eq!(report.stdout.last().unwrap(), "plain");
    }

    #[test]
    fn empty_results_print_nothing() {
        let report = render_test(&[]);
        assert_eq!(
            report,
            Report {
                stdout: vec![],
                stderr: vec![],
                stdout_head: 0,
            }
        );
    }

    #[test]
    fn real_template_snippets_are_non_empty() {
        let report = render(
            &[
                result(CLAUDE_MD, Outcome::Skipped { configured: false }),
                result(SETTINGS, Outcome::Skipped { configured: false }),
            ],
            &Style::plain(),
            Path::new("."),
        );
        assert!(report.stdout.iter().any(|l| l.starts_with("## ")));
        assert!(!report.stdout.iter().any(|l| l.starts_with("# ")));
        assert!(
            report
                .stdout
                .iter()
                .any(|l| l.contains("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS"))
        );
    }

    const RICH: Style = Style {
        rich: true,
        color: false,
    };

    fn rich(results: &[FileResult]) -> Report {
        render_with(results, &RICH, Path::new("."), FILES)
    }

    fn rich_in(dir: &str, results: &[FileResult]) -> Report {
        render_with(results, &RICH, Path::new(dir), FILES)
    }

    /// Everything after the banner, which is the only part allowed to carry ESC.
    fn without_banner(lines: &[String]) -> &[String] {
        let banner = RICH.banner().len();
        &lines[banner..]
    }

    #[test]
    fn plain_render_is_the_legacy_output() {
        let report = render_test(&[
            result(CLAUDE_MD, Outcome::Skipped { configured: false }),
            result("docs/x.md", Outcome::Added),
            failed(SETTINGS),
        ]);
        assert_eq!(
            report,
            Report {
                stdout: vec![
                    "skipped (exists): CLAUDE.md".into(),
                    "added: docs/x.md".into(),
                    "".into(),
                    "CLAUDE.md exists and was left unchanged. If it lacks this, add:".into(),
                    "".into(),
                    "## Section".into(),
                    "body".into(),
                ],
                stderr: vec!["failed: .claude/settings.local.json: boom".into()],
                stdout_head: 7,
            }
        );
    }

    #[test]
    fn rich_keeps_the_stable_substrings() {
        let report = rich(&[
            result("a", Outcome::Added),
            result("b", Outcome::Skipped { configured: false }),
            failed("c"),
        ]);
        let has = |lines: &[String], text: &str| lines.iter().any(|l| l.contains(text));
        assert!(has(&report.stdout, "added: a"));
        assert!(has(&report.stdout, "skipped (exists): b"));
        assert!(has(&report.stderr, "failed: c: boom"));
        assert!(!has(&report.stdout, "failed:"));
        assert!(!has(&report.stderr, "added"));
    }

    #[test]
    fn rich_file_lines_start_with_their_glyph() {
        let report = rich(&[
            result("a", Outcome::Added),
            result("b", Outcome::Skipped { configured: false }),
            failed("c"),
        ]);
        let body = without_banner(&report.stdout);
        assert_eq!(body[0], format!("{} added: a", RICH.glyph(Glyph::Added)));
        assert_eq!(
            body[1],
            format!("{} skipped (exists): b", RICH.glyph(Glyph::Skipped))
        );
        assert_eq!(
            report.stderr,
            [format!("{} failed: c: boom", RICH.glyph(Glyph::Failed))]
        );
    }

    #[test]
    fn rich_summary_counts_each_outcome() {
        let cases: [(Vec<FileResult>, &str); 3] = [
            (
                vec![],
                "Done: 0 added, 0 skipped, 0 failed. Nothing was overwritten.",
            ),
            (
                vec![
                    result("a", Outcome::Skipped { configured: false }),
                    result("b", Outcome::Skipped { configured: false }),
                ],
                "Done: 0 added, 2 skipped, 0 failed. Nothing was overwritten.",
            ),
            (
                vec![result("a", Outcome::Added), failed("b"), failed("c")],
                "Done: 1 added, 0 skipped, 2 failed. Nothing was overwritten.",
            ),
        ];
        for (results, summary) in cases {
            let report = rich(&results);
            assert!(report.stdout.iter().any(|l| l == summary), "{summary}");
        }
    }

    #[test]
    fn rich_next_steps_only_for_skipped_claude_md_and_settings() {
        let untouched = "Next steps (your files were left untouched)";
        let none = rich(&[
            result(CLAUDE_MD, Outcome::Added),
            result(SETTINGS, Outcome::Added),
            result("docs/x.md", Outcome::Skipped { configured: false }),
            failed("y"),
        ]);
        assert!(none.stdout.iter().any(|l| l == "Next steps"));
        assert!(!none.stdout.iter().any(|l| l.contains("maestro print")));

        let md = rich(&[result(CLAUDE_MD, Outcome::Skipped { configured: false })]);
        assert!(md.stdout.iter().any(|l| l == untouched));
        assert!(
            md.stdout
                .iter()
                .any(|l| l.ends_with("claude-md >> CLAUDE.md"))
        );
        assert!(!md.stdout.iter().any(|l| l.contains("print settings")));

        let settings = rich(&[result(SETTINGS, Outcome::Skipped { configured: false })]);
        assert!(settings.stdout.iter().any(|l| l == untouched));
        assert!(
            settings
                .stdout
                .iter()
                .any(|l| l.trim() == "maestro print settings")
        );
        assert!(!settings.stdout.iter().any(|l| l.contains("claude-md")));
    }

    #[test]
    fn rich_next_steps_are_numbered_and_end_with_the_tmux_check() {
        let report = rich(&[
            result(CLAUDE_MD, Outcome::Skipped { configured: false }),
            result(SETTINGS, Outcome::Skipped { configured: false }),
        ]);
        let start = report
            .stdout
            .iter()
            .position(|l| l.starts_with("Next steps"))
            .unwrap();
        assert_eq!(
            report.stdout[start..],
            [
                "Next steps (your files were left untouched)",
                "  1. Add the maestro section to CLAUDE.md:",
                "       maestro print claude-md >> CLAUDE.md",
                "  2. Merge these keys into .claude/settings.local.json (keep yours):",
                "       maestro print settings",
                "  3. Then check tmux with `maestro doctor`.",
                "",
                "  Or let maestro append the CLAUDE.md section:",
                "       maestro add claude-tmux --merge",
            ]
        );
    }

    #[test]
    fn rich_never_dumps_the_snippets() {
        let report = rich(&[
            result(CLAUDE_MD, Outcome::Skipped { configured: false }),
            result(SETTINGS, Outcome::Skipped { configured: false }),
        ]);
        assert!(!report.stdout.iter().any(|l| l.contains("## Section")));
        assert!(!report.stdout.iter().any(|l| l == "{"));
    }

    #[test]
    fn rich_failures_go_to_stderr_only_and_still_count() {
        let report = rich(&[failed("c")]);
        assert_eq!(report.stderr.len(), 1);
        assert!(!report.stdout.iter().any(|l| l.contains("boom")));
        assert!(report.stdout.iter().any(|l| l.contains("1 failed")));
    }

    #[test]
    fn rich_all_failed_has_a_single_blank_line_after_the_banner() {
        let report = rich(&[failed("a"), failed("b")]);
        let body = without_banner(&report.stdout);
        assert!(body[0].starts_with("Done:"), "{body:?}");
        let banner = RICH.banner();
        assert_eq!(banner.last().map(String::as_str), Some(""));
        assert_ne!(report.stdout[banner.len() - 2], "");
    }

    #[test]
    fn rich_stdout_head_stops_before_the_summary_blank_line() {
        let report = rich(&[result("a", Outcome::Added), failed("b")]);
        let (head, tail) = report.stdout.split_at(report.stdout_head);
        assert!(head.last().is_some_and(|l| l == "+ added: a"));
        assert!(tail[0].is_empty() && tail[1].starts_with("Done:"));
    }

    #[test]
    fn plain_stdout_head_covers_all_of_stdout() {
        let report = render_test(&[result("a", Outcome::Added), failed("b")]);
        assert_eq!(report.stdout_head, report.stdout.len());
    }

    #[test]
    fn rich_has_no_escape_outside_the_banner() {
        let style = Style {
            rich: true,
            color: true,
        };
        let report = render_with(
            &[
                result(CLAUDE_MD, Outcome::Skipped { configured: false }),
                result("a", Outcome::Added),
                failed("c"),
            ],
            &style,
            Path::new("."),
            FILES,
        );
        let banner = style.banner().len();
        assert!(report.stdout[banner..].iter().all(|l| !l.contains('\x1b')));
        assert!(report.stderr.iter().all(|l| !l.contains('\x1b')));
    }

    #[test]
    fn rich_output_starts_with_the_banner_and_plain_has_none() {
        let report = rich(&[]);
        assert_eq!(report.stdout[..RICH.banner().len()], RICH.banner()[..]);
        assert!(render_test(&[]).stdout.is_empty());
    }

    #[test]
    fn rich_prose_fits_in_72_columns() {
        let report = rich(&[
            result(CLAUDE_MD, Outcome::Skipped { configured: false }),
            result(SETTINGS, Outcome::Skipped { configured: false }),
            result("docs/x.md", Outcome::Added),
        ]);
        for line in &report.stdout {
            assert!(line.len() <= 72, "{line:?} is {} columns", line.len());
        }
    }

    #[test]
    fn rich_commands_carry_the_dir_and_quote_it_only_when_needed() {
        let cases = [
            (
                "proj",
                "claude-md >> proj/CLAUDE.md",
                "into proj/.claude/settings.local.json",
            ),
            (
                "/a/b-c_d.e",
                "claude-md >> /a/b-c_d.e/CLAUDE.md",
                "into /a/b-c_d.e/.claude",
            ),
            (
                "my proj",
                "claude-md >> 'my proj/CLAUDE.md'",
                "into 'my proj/.claude/settings.local.json'",
            ),
            (
                "it's",
                "claude-md >> 'it'\\''s/CLAUDE.md'",
                "into 'it'\\''s/.claude",
            ),
        ];
        for (dir, command, prose) in cases {
            let report = rich_in(
                dir,
                &[
                    result(CLAUDE_MD, Outcome::Skipped { configured: false }),
                    result(SETTINGS, Outcome::Skipped { configured: false }),
                ],
            );
            let has = |text: &str| report.stdout.iter().any(|l| l.contains(text));
            assert!(has(command), "{dir}: {command}");
            assert!(has(prose), "{dir}: {prose}");
        }
    }

    #[test]
    fn dot_dir_adds_no_prefix_and_escape_in_dir_is_neutralised() {
        let report = rich_in(
            ".",
            &[result(CLAUDE_MD, Outcome::Skipped { configured: false })],
        );
        assert!(report.stdout.iter().any(|l| l.ends_with(">> CLAUDE.md")));
        let report = rich_in(
            "a\x1b[31mb",
            &[result(CLAUDE_MD, Outcome::Skipped { configured: false })],
        );
        assert!(report.stdout.iter().all(|l| !l.contains('\x1b')));
    }

    #[test]
    fn print_claude_md_is_a_blank_line_then_the_untitled_section() {
        let lines = render_print(&PrintTarget::ClaudeMd);
        assert_eq!(lines[0], "");
        assert!(lines[1].starts_with("## "));
        assert_eq!(lines[1..].join("\n"), template::claude_md_section());
        assert!(lines.iter().all(|l| !l.contains('\x1b')));
    }

    #[test]
    fn print_settings_is_the_template_file_verbatim() {
        let lines = render_print(&PrintTarget::Settings);
        assert_eq!(format!("{}\n", lines.join("\n")), template::settings_json());
    }

    #[test]
    fn every_template_file_renders_in_both_styles() {
        for file in template::FILES {
            for style in [Style::plain(), RICH] {
                let report = render_with(
                    &[result(file.path, Outcome::Skipped { configured: false })],
                    &style,
                    Path::new("."),
                    template::FILES,
                );
                let line = format!("skipped (exists): {}", file.path);
                assert!(
                    report.stdout.iter().any(|l| l.contains(&line)),
                    "{}",
                    file.path
                );
                assert!(report.stderr.is_empty());
            }
        }
    }

    #[test]
    fn rich_failure_replaces_the_tmux_step_with_a_retry() {
        let report = rich(&[
            result(SETTINGS, Outcome::Skipped { configured: false }),
            failed("c"),
        ]);
        let text = report.stdout.join("\n");
        assert!(
            text.contains("  2. Fix the cause above, then re-run `maestro add claude-tmux`.\n"),
            "{text}"
        );
        assert!(text.contains("     Existing files are left unchanged."));
        assert!(!text.contains("check tmux"));
        assert!(!text.contains("Check tmux"));
    }

    #[test]
    fn rich_lone_tmux_step_has_no_then() {
        let report = rich(&[result("a", Outcome::Added)]);
        assert!(
            report
                .stdout
                .iter()
                .any(|l| l == "  1. Check tmux with `maestro doctor`.")
        );
        let both = rich(&[result(CLAUDE_MD, Outcome::Skipped { configured: false })]);
        assert!(
            both.stdout
                .iter()
                .any(|l| l == "  2. Then check tmux with `maestro doctor`.")
        );
    }

    #[test]
    fn rich_gitignore_step_only_when_settings_was_added_before_tmux() {
        let added = rich(&[result(SETTINGS, Outcome::Added)]);
        let start = added
            .stdout
            .iter()
            .position(|l| l.starts_with("Next steps"))
            .unwrap();
        assert_eq!(
            added.stdout[start..],
            [
                "Next steps",
                "  1. If it is not already ignored, add .claude/settings.local.json to .gitignore.",
                "  2. Then check tmux with `maestro doctor`.",
            ]
        );
        for outcome in [
            Outcome::Skipped { configured: false },
            Outcome::Skipped { configured: true },
        ] {
            let text = rich(&[result(SETTINGS, outcome)]).stdout.join("\n");
            assert!(!text.contains(".gitignore"), "{text}");
        }
        assert!(
            !rich(&[failed(SETTINGS)])
                .stdout
                .join("\n")
                .contains(".gitignore")
        );
        assert!(
            !render_test(&[result(SETTINGS, Outcome::Added)])
                .stdout
                .join("\n")
                .contains("gitignore")
        );
    }

    #[test]
    fn plain_configured_claude_md_is_noted_but_settings_never_is() {
        let report = render_test(&[
            result(CLAUDE_MD, Outcome::Skipped { configured: true }),
            result(SETTINGS, Outcome::Skipped { configured: false }),
        ]);
        let text = report.stdout.join("\n");
        assert!(text.contains("CLAUDE.md exists and looks already configured; left unchanged."));
        assert!(!text.contains(".claude/settings.local.json exists and looks"));
        assert!(text.contains("If it lacks these keys, merge:"));
    }

    #[test]
    fn plain_manual_prints_reason_snippet_and_the_trailer() {
        let report = render_test(&[result(
            CLAUDE_MD,
            Outcome::Manual(ManualReason::WouldExceedLimit),
        )]);
        assert_eq!(
            report.stdout[0],
            "manual: CLAUDE.md: would be larger than 1 MiB after appending; left unchanged"
        );
        assert!(report.stdout.iter().any(|l| l == "## Section"));
        assert_eq!(
            report.stdout.last().unwrap(),
            "manual steps remain: 1 file(s) (see above)"
        );
    }

    #[test]
    fn rich_merge_outcomes_and_summary() {
        let report = rich(&[
            result(CLAUDE_MD, Outcome::Appended),
            result(SETTINGS, Outcome::Skipped { configured: false }),
            result("docs/x.md", Outcome::Unchanged),
            result("m", Outcome::Manual(ManualReason::ReadOnly)),
        ]);
        let text = report.stdout.join("\n");
        assert!(text.contains("appended: CLAUDE.md"));
        assert!(text.contains("unchanged: docs/x.md"));
        assert!(text.contains("    not appended (read-only); left unchanged"));
        assert!(text.contains(
            "Done: 0 added, 1 appended, 1 unchanged, 1 manual, 1 skipped, 0 failed. Nothing was overwritten."
        ));
        assert!(
            text.contains("\nNext steps\n"),
            "appended => no untouched note"
        );
    }

    #[test]
    fn failed_text_has_control_characters_neutralised() {
        let error = io::Error::other("bad\x1b[31m");
        assert_eq!(failed_text(&error), "bad?[31m");
    }
}
