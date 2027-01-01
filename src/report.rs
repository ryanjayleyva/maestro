//! Turns install results into the text maestro prints. Does no I/O.

use crate::install::{FileResult, Outcome};
use crate::template::{self, TemplateFile};

const CLAUDE_MD: &str = "CLAUDE.md";
const SETTINGS: &str = ".claude/settings.local.json";

/// Lines to print, without trailing newlines.
#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

/// One line per file, in result order. For a skipped `CLAUDE.md` or
/// `.claude/settings.local.json`, the snippet to add by hand follows the file lines.
pub fn render(results: &[FileResult]) -> Report {
    render_with(results, template::FILES)
}

fn render_with(results: &[FileResult], files: &[TemplateFile]) -> Report {
    let mut report = Report {
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    for result in results {
        match &result.outcome {
            Outcome::Added => report.stdout.push(format!("added: {}", result.path)),
            Outcome::Skipped => report
                .stdout
                .push(format!("skipped (exists): {}", result.path)),
            Outcome::Failed(error) => report
                .stderr
                .push(format!("failed: {}: {error}", result.path)),
        }
    }
    for result in results {
        if matches!(result.outcome, Outcome::Skipped)
            && let Some(snippet) = snippet(result.path, files)
        {
            report.stdout.push(String::new());
            report.stdout.push(format!(
                "{} exists and was left unchanged. {}",
                result.path,
                lead_in(result.path)
            ));
            report.stdout.push(String::new());
            report.stdout.extend(snippet.lines().map(str::to_owned));
        }
    }
    report
}

/// Settings is a whole JSON object, so pasting it would break the user's file.
fn lead_in(path: &str) -> &'static str {
    if path == SETTINGS {
        "If it lacks these keys, merge:"
    } else {
        "If it lacks this, add:"
    }
}

/// Taken from the template's own file so the text is not duplicated here.
fn snippet<'a>(path: &str, files: &'a [TemplateFile]) -> Option<&'a str> {
    let contents = files.iter().find(|f| f.path == path)?.contents;
    match path {
        // Drop the top-level title: the user's file already has its own.
        CLAUDE_MD => Some(match contents.find("\n## ") {
            Some(start) => contents[start + 1..].trim_end(),
            None => contents.trim_end(),
        }),
        SETTINGS => Some(contents),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        render_with(results, FILES)
    }

    #[test]
    fn added_line() {
        let report = render_test(&[result("docs/x.md", Outcome::Added)]);
        assert_eq!(report.stdout, ["added: docs/x.md"]);
        assert!(report.stderr.is_empty());
    }

    #[test]
    fn skipped_line() {
        let report = render_test(&[result("docs/x.md", Outcome::Skipped)]);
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
            result("a", Outcome::Skipped),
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
        let report = render_test(&[result(CLAUDE_MD, Outcome::Skipped)]);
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
        let report = render_test(&[result(SETTINGS, Outcome::Skipped)]);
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
            result(SETTINGS, Outcome::Skipped),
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
            result(CLAUDE_MD, Outcome::Skipped),
            result("docs/x.md", Outcome::Added),
            result(SETTINGS, Outcome::Skipped),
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
        let report = render_test(&[result("docs/x.md", Outcome::Skipped)]);
        assert_eq!(report.stdout.len(), 1);
    }

    #[test]
    fn claude_md_without_a_section_uses_the_whole_file() {
        let files = [TemplateFile {
            path: CLAUDE_MD,
            contents: "plain\n",
        }];
        let report = render_with(&[result(CLAUDE_MD, Outcome::Skipped)], &files);
        assert_eq!(report.stdout.last().unwrap(), "plain");
    }

    #[test]
    fn empty_results_print_nothing() {
        let report = render_test(&[]);
        assert_eq!(
            report,
            Report {
                stdout: vec![],
                stderr: vec![]
            }
        );
    }

    #[test]
    fn real_template_snippets_are_non_empty() {
        let report = render(&[
            result(CLAUDE_MD, Outcome::Skipped),
            result(SETTINGS, Outcome::Skipped),
        ]);
        assert!(report.stdout.iter().any(|l| l.starts_with("## ")));
        assert!(!report.stdout.iter().any(|l| l.starts_with("# ")));
        assert!(
            report
                .stdout
                .iter()
                .any(|l| l.contains("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS"))
        );
    }
}
