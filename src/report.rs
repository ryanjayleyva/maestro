//! Turns install results into the text maestro prints. Does no I/O.
//!
//! Nothing here ever sees the contents of a user's file: outcomes carry only
//! fixed reasons.

use crate::install::{FileResult, Outcome};
use crate::style::{Glyph, Paint, Style};
use crate::template::{Template, TemplateFile};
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
pub fn render(template: &Template, results: &[FileResult], style: &Style, dir: &Path) -> Report {
    if style.rich {
        render_rich(template, results, style, dir)
    } else {
        render_plain(template, results)
    }
}

/// The lines `maestro print` emits: raw template text, never decorated.
/// The merge doc prints as its untitled section; every other file verbatim.
pub fn render_print(template: &Template, file: &TemplateFile) -> Vec<String> {
    let text = match template.merge_doc() {
        Some(doc) if doc.path == file.path => {
            // The blank first line keeps `>>` from gluing onto the last line of the user's file.
            std::iter::once("").chain(doc.section.lines()).collect()
        }
        _ => file.contents.lines().collect::<Vec<_>>(),
    };
    text.into_iter().map(str::to_owned).collect()
}

/// The word that leads a file's line, shared by plain and rich output.
fn verb(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Added => "added",
        Outcome::Skipped { .. } => "skipped (exists)",
        Outcome::Appended => "appended",
        Outcome::Unchanged => "unchanged",
        Outcome::Manual(_) => "manual",
        Outcome::Failed(_) => "failed",
    }
}

/// Control characters (say ESC in a directory name) must not reach a terminal.
pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn failed_text(error: &std::io::Error) -> String {
    clean(&error.to_string())
}

fn render_plain(template: &Template, results: &[FileResult]) -> Report {
    let mut report = Report {
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_head: 0,
    };
    for result in results {
        let line = format!("{}: {}", verb(&result.outcome), result.path);
        match &result.outcome {
            Outcome::Manual(reason) => report
                .stdout
                .push(format!("{line}: {reason}; left unchanged")),
            Outcome::Failed(error) => report
                .stderr
                .push(format!("{line}: {}", failed_text(error))),
            _ => report.stdout.push(line),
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
                if let Some((lead_in, snippet)) = snippet(template, path) {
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
fn snippet(template: &Template, path: &str) -> Option<(&'static str, &'static str)> {
    if let Some(doc) = template.merge_doc().filter(|doc| doc.path == path) {
        // Without the top-level title: the user's file already has its own.
        return Some(("If it lacks this, add:", doc.section));
    }
    // A whole JSON object, so pasting it would break the user's file.
    let settings = template.settings().filter(|file| file.path == path)?;
    Some(("If it lacks these keys, merge:", settings.contents))
}

/// What the user still has to do by hand after a run.
#[derive(Debug, PartialEq, Eq)]
enum NextStep {
    /// Carries the path of the file the step is about.
    AddMergeDocSection(&'static str),
    MergeSettings(&'static str),
    IgnoreSettings(&'static str),
    FixFailures,
    CheckTmux,
}

/// Manual steps for files that still need them, then either the retry (when
/// something failed, so tmux is not the next concern) or the tmux check.
fn next_steps(template: &Template, results: &[FileResult]) -> Vec<NextStep> {
    let outcome = |path: &str| results.iter().find(|r| r.path == path).map(|r| &r.outcome);
    let mut steps = Vec::new();
    if let Some(doc) = template.merge_doc()
        && matches!(
            outcome(doc.path),
            Some(Outcome::Skipped { configured: false } | Outcome::Manual(_))
        )
    {
        steps.push(NextStep::AddMergeDocSection(doc.path));
    }
    if let Some(settings) = template.settings() {
        match outcome(settings.path) {
            Some(Outcome::Skipped { .. }) => steps.push(NextStep::MergeSettings(settings.path)),
            Some(Outcome::Added) => steps.push(NextStep::IgnoreSettings(settings.path)),
            _ => {}
        }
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

fn render_rich(template: &Template, results: &[FileResult], style: &Style, dir: &Path) -> Report {
    let mut report = Report {
        stdout: style.banner(),
        stderr: Vec::new(),
        stdout_head: 0,
    };
    for result in results {
        let path = result.path;
        let line = |glyph: Glyph, text: String| format!("{} {text}", style.glyph(glyph));
        let headline = format!("{}: {path}", verb(&result.outcome));
        let (glyph, detail) = match &result.outcome {
            Outcome::Added => (Glyph::Added, None),
            Outcome::Skipped { configured } => (
                Glyph::Skipped,
                Some(if *configured {
                    "left unchanged; looks already configured".to_owned()
                } else {
                    "left unchanged".to_owned()
                }),
            ),
            Outcome::Appended => (
                Glyph::Added,
                Some("maestro section added at the end; existing text untouched".to_owned()),
            ),
            Outcome::Unchanged => (
                Glyph::Skipped,
                Some("looks already configured; nothing to do".to_owned()),
            ),
            Outcome::Manual(reason) => (
                Glyph::Warn,
                Some(format!("not appended ({reason}); left unchanged")),
            ),
            Outcome::Failed(error) => {
                let failed = line(Glyph::Failed, format!("{headline}: {}", failed_text(error)));
                report.stderr.push(style.paint(Paint::Error, &failed));
                continue;
            }
        };
        report.stdout.push(line(glyph, headline));
        report
            .stdout
            .extend(detail.map(|text| style.paint(Paint::Dim, &format!("    {text}"))));
    }
    report.stdout_head = report.stdout.len();
    // The banner already ends with a blank line; do not stack a second one.
    if report.stdout.last().is_some_and(|line| !line.is_empty()) {
        report.stdout.push(String::new());
    }
    report
        .stdout
        .push(style.paint(Paint::Bold, &summary(results)));
    report.stdout.push(String::new());

    let steps = next_steps(template, results);
    let appended = results
        .iter()
        .any(|r| matches!(r.outcome, Outcome::Appended));
    let by_hand = steps.iter().any(|s| {
        matches!(
            s,
            NextStep::AddMergeDocSection(_) | NextStep::MergeSettings(_)
        )
    });
    let heading = if by_hand && !appended {
        "Next steps (your files were left untouched)"
    } else {
        "Next steps"
    };
    report.stdout.push(style.paint(Paint::Bold, heading));
    for (number, step) in steps.iter().enumerate() {
        report
            .stdout
            .extend(step_lines(template, number + 1, step, dir));
    }
    // Only a plain skip can be fixed by `--merge`; a refused merge would refuse again.
    let offered = template.merge_doc().filter(|doc| {
        results.iter().any(|r| {
            r.path == doc.path && matches!(r.outcome, Outcome::Skipped { configured: false })
        })
    });
    if let Some(doc) = offered {
        report.stdout.push(String::new());
        report
            .stdout
            .push(format!("  Or let maestro append the {} section:", doc.path));
        report
            .stdout
            .push(format!("       {}", merge_command(template, dir)));
    }
    report
}

/// `maestro add <template> --merge`, carrying `--dir` when it was given.
fn merge_command(template: &Template, dir: &Path) -> String {
    let name = template.name();
    if dir == Path::new(".") {
        format!("maestro add {name} --merge")
    } else {
        format!(
            "maestro add {name} --dir {} --merge",
            shell_word(&clean(&dir.to_string_lossy()))
        )
    }
}

fn step_lines(template: &Template, number: usize, step: &NextStep, dir: &Path) -> Vec<String> {
    match step {
        NextStep::AddMergeDocSection(path) => vec![
            format!("  {number}. Add the maestro section to {path}:"),
            format!(
                "       maestro print {} {path} >> {}",
                template.name(),
                shell_word(&in_dir(dir, path))
            ),
        ],
        NextStep::MergeSettings(path) => vec![
            format!(
                "  {number}. Merge these keys into {} (keep yours):",
                shell_word(&in_dir(dir, path))
            ),
            format!("       maestro print {} {path}", template.name()),
        ],
        NextStep::IgnoreSettings(path) => vec![format!(
            "  {number}. If it is not already ignored, add {path} to .gitignore."
        )],
        NextStep::FixFailures => vec![
            format!(
                "  {number}. Fix the cause above, then re-run `maestro add {}`.",
                template.name()
            ),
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

    use crate::template::{self, TemplateFile};

    const CLAUDE_MD: &str = "CLAUDE.md";
    const SETTINGS: &str = ".claude/settings.local.json";

    const TEST: Template = Template::new(
        "claude-tmux",
        &[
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
        ],
        Some(CLAUDE_MD),
        Some(SETTINGS),
    );

    fn result(path: &'static str, outcome: Outcome) -> FileResult {
        FileResult { path, outcome }
    }

    fn failed(path: &'static str) -> FileResult {
        result(path, Outcome::Failed(io::Error::other("boom")))
    }

    fn render_test(results: &[FileResult]) -> Report {
        render(&TEST, results, &Style::plain(), Path::new("."))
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
    fn a_template_without_a_merge_doc_or_settings_has_no_special_steps() {
        const PLAIN: Template = Template::new(
            "plain",
            &[TemplateFile {
                path: "AGENTS.md",
                contents: "agents\n",
            }],
            None,
            None,
        );
        let skipped = [result("AGENTS.md", Outcome::Skipped { configured: false })];
        for style in [Style::plain(), RICH] {
            let text = render(&PLAIN, &skipped, &style, Path::new("."))
                .stdout
                .join("\n");
            assert!(!text.contains("maestro print"), "{text}");
            assert!(!text.contains("--merge"), "{text}");
            assert!(!text.contains("CLAUDE.md"), "{text}");
        }
        let rich = render(&PLAIN, &skipped, &RICH, Path::new("."))
            .stdout
            .join("\n");
        assert!(rich.contains("Check tmux with `maestro doctor`."), "{rich}");
    }

    #[test]
    fn hints_follow_the_merge_docs_own_path() {
        const OTHER: Template = Template::new(
            "other",
            &[TemplateFile {
                path: "AGENTS.md",
                contents: "# T\n\n## Agents\nbody\n",
            }],
            Some("AGENTS.md"),
            None,
        );
        let skipped = [result("AGENTS.md", Outcome::Skipped { configured: false })];
        let text = render(&OTHER, &skipped, &RICH, Path::new("proj"))
            .stdout
            .join("\n");
        assert!(
            text.contains("Add the maestro section to AGENTS.md:"),
            "{text}"
        );
        assert!(
            text.contains("maestro print other AGENTS.md >> proj/AGENTS.md"),
            "{text}"
        );
        assert!(
            text.contains("Or let maestro append the AGENTS.md section:"),
            "{text}"
        );
        assert!(
            text.contains("maestro add other --dir proj --merge"),
            "{text}"
        );
        assert!(!text.contains("CLAUDE.md"), "{text}");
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
            &template::CLAUDE_TMUX,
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
        render(&TEST, results, &RICH, Path::new("."))
    }

    fn rich_in(dir: &str, results: &[FileResult]) -> Report {
        render(&TEST, results, &RICH, Path::new(dir))
    }

    /// Everything after the banner.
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
                .any(|l| l.ends_with("claude-tmux CLAUDE.md >> CLAUDE.md"))
        );
        assert!(
            !md.stdout
                .iter()
                .any(|l| l.contains("print claude-tmux .claude/settings.local.json"))
        );

        let settings = rich(&[result(SETTINGS, Outcome::Skipped { configured: false })]);
        assert!(settings.stdout.iter().any(|l| l == untouched));
        assert!(
            settings
                .stdout
                .iter()
                .any(|l| l.trim() == "maestro print claude-tmux .claude/settings.local.json")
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
                "       maestro print claude-tmux CLAUDE.md >> CLAUDE.md",
                "  2. Merge these keys into .claude/settings.local.json (keep yours):",
                "       maestro print claude-tmux .claude/settings.local.json",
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
    fn rich_color_paints_failures_details_summary_and_heading() {
        let style = Style {
            rich: true,
            color: true,
        };
        let report = render(
            &TEST,
            &[
                result(CLAUDE_MD, Outcome::Skipped { configured: false }),
                result("a", Outcome::Added),
                failed("c"),
            ],
            &style,
            Path::new("."),
        );
        let banner = style.banner().len();
        assert_eq!(
            &report.stdout[banner..],
            [
                "- skipped (exists): CLAUDE.md".to_owned(),
                style.paint(Paint::Dim, "    left unchanged"),
                "+ added: a".to_owned(),
                String::new(),
                style.paint(
                    Paint::Bold,
                    "Done: 1 added, 1 skipped, 1 failed. Nothing was overwritten.",
                ),
                String::new(),
                style.paint(Paint::Bold, "Next steps (your files were left untouched)"),
                "  1. Add the maestro section to CLAUDE.md:".to_owned(),
                "       maestro print claude-tmux CLAUDE.md >> CLAUDE.md".to_owned(),
                "  2. Fix the cause above, then re-run `maestro add claude-tmux`.".to_owned(),
                "     Existing files are left unchanged.".to_owned(),
                String::new(),
                "  Or let maestro append the CLAUDE.md section:".to_owned(),
                "       maestro add claude-tmux --merge".to_owned(),
            ]
        );
        assert_eq!(
            report.stderr,
            [style.paint(Paint::Error, "x failed: c: boom")]
        );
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
                "claude-tmux CLAUDE.md >> proj/CLAUDE.md",
                "into proj/.claude/settings.local.json",
            ),
            (
                "/a/b-c_d.e",
                "claude-tmux CLAUDE.md >> /a/b-c_d.e/CLAUDE.md",
                "into /a/b-c_d.e/.claude",
            ),
            (
                "my proj",
                "claude-tmux CLAUDE.md >> 'my proj/CLAUDE.md'",
                "into 'my proj/.claude/settings.local.json'",
            ),
            (
                "it's",
                "claude-tmux CLAUDE.md >> 'it'\\''s/CLAUDE.md'",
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

    fn printed(path: &str) -> Vec<String> {
        let file = template::CLAUDE_TMUX.file(path).unwrap();
        render_print(&template::CLAUDE_TMUX, file)
    }

    #[test]
    fn print_of_the_merge_doc_is_a_blank_line_then_the_untitled_section() {
        let lines = printed("CLAUDE.md");
        assert_eq!(lines[0], "");
        assert!(lines[1].starts_with("## "));
        assert_eq!(
            lines[1..].join("\n"),
            template::CLAUDE_TMUX.merge_doc().unwrap().section
        );
        assert!(lines.iter().all(|l| !l.contains('\x1b')));
    }

    #[test]
    fn print_of_any_other_file_is_verbatim() {
        for file in template::CLAUDE_TMUX.files() {
            if file.path == "CLAUDE.md" {
                continue;
            }
            let lines = printed(file.path);
            assert_eq!(
                format!("{}\n", lines.join("\n")),
                file.contents,
                "{}",
                file.path
            );
        }
    }

    #[test]
    fn every_template_file_renders_in_both_styles() {
        for file in template::CLAUDE_TMUX.files() {
            for style in [Style::plain(), RICH] {
                let report = render(
                    &template::CLAUDE_TMUX,
                    &[result(file.path, Outcome::Skipped { configured: false })],
                    &style,
                    Path::new("."),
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
    fn rich_merge_command_carries_the_dir_and_quotes_it_only_when_needed() {
        let skipped = [result(CLAUDE_MD, Outcome::Skipped { configured: false })];
        let text = |dir: &str| rich_in(dir, &skipped).stdout.join("\n");

        assert!(text(".").ends_with("       maestro add claude-tmux --merge"));
        assert!(!text(".").contains("--dir"));
        assert!(text("proj").contains("maestro add claude-tmux --dir proj --merge"));
        assert!(text("my proj").contains("maestro add claude-tmux --dir 'my proj' --merge"));
    }

    #[test]
    fn rich_merge_hint_is_only_offered_when_merge_was_not_tried() {
        let hint = "Or let maestro append";
        let text = |outcome| rich(&[result(CLAUDE_MD, outcome)]).stdout.join("\n");

        assert!(text(Outcome::Skipped { configured: false }).contains(hint));
        // A refused merge would refuse again, so it is not suggested.
        for reason in [
            ManualReason::Symlink,
            ManualReason::ReadOnly,
            ManualReason::TooLarge,
        ] {
            let out = text(Outcome::Manual(reason));
            assert!(!out.contains(hint), "{reason}");
            assert!(
                out.contains("maestro print claude-tmux CLAUDE.md >>"),
                "{reason}"
            );
        }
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
