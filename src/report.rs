//! Turns install results into the text maestro prints. Does no I/O.
//!
//! Nothing here ever sees the contents of a user's file: outcomes carry only
//! fixed reasons and key names taken from the template.

use crate::cli::PrintTarget;
use crate::detect::Detection;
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

/// The two files maestro can inspect and merge; every other file is only
/// ever added or skipped.
fn is_mergeable(path: &str) -> bool {
    path == CLAUDE_MD || path == SETTINGS
}

/// Control characters (say ESC in a directory name) must not reach a terminal.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Names only, never values: the keys come from the template.
fn conflict_text<K: AsRef<str>>(keys: &[K]) -> String {
    let names: Vec<&str> = keys.iter().map(AsRef::as_ref).collect();
    match names.as_slice() {
        [one] => format!("{one} is already set to a different value"),
        many => format!("{} are already set to different values", many.join(", ")),
    }
}

/// Files that still need the user's hands: a conflict or a refused merge.
fn needs_attention(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Conflict(_) | Outcome::Manual(_))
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
            Outcome::Skipped(_) => report.stdout.push(format!("skipped (exists): {path}")),
            Outcome::Appended => report.stdout.push(format!("appended: {path}")),
            Outcome::Merged => report.stdout.push(format!("merged: {path}")),
            Outcome::Unchanged => report.stdout.push(format!("unchanged: {path}")),
            Outcome::Conflict(keys) => report.stdout.push(format!(
                "conflict: {path}: {}; left unchanged",
                conflict_text(keys)
            )),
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
            Outcome::Skipped(Detection::Present) if is_mergeable(path) => {
                // Consecutive notes stay together under one blank line.
                if !last_was_note {
                    report.stdout.push(String::new());
                }
                report.stdout.push(format!(
                    "{path} exists and looks already configured; left unchanged."
                ));
                is_note = true;
            }
            Outcome::Skipped(_) | Outcome::Manual(_) => {
                if let Some((lead_in, snippet)) = snippet(path, files) {
                    report.stdout.push(String::new());
                    report
                        .stdout
                        .push(format!("{path} exists and was left unchanged. {lead_in}"));
                    report.stdout.push(String::new());
                    report.stdout.extend(snippet.lines().map(str::to_owned));
                }
            }
            Outcome::Conflict(_) => {
                if let Some((_, snippet)) = snippet(path, files) {
                    report.stdout.push(String::new());
                    report.stdout.push(format!(
                        "{path} exists and was left unchanged. Your value differs from the template; if you want the template's, edit it by hand. Template keys:"
                    ));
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
        .filter(|r| needs_attention(&r.outcome))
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
    ReviewSettings,
    FixFailures,
    CheckTmux,
}

/// Manual steps for files that still need them, then either the retry (when
/// something failed, so tmux is not the next concern) or the tmux check.
/// Files that were added, merged, appended, unchanged or look configured
/// need nothing.
fn next_steps(results: &[FileResult]) -> Vec<NextStep> {
    // `Some(true)`: a conflict to review; `Some(false)`: a merge to do by hand.
    let pending = |path: &str| {
        let result = results.iter().find(|r| r.path == path)?;
        match &result.outcome {
            Outcome::Skipped(Detection::Missing | Detection::Unknown) | Outcome::Manual(_) => {
                Some(false)
            }
            Outcome::Conflict(_) => Some(true),
            _ => None,
        }
    };
    let mut steps = Vec::new();
    if pending(CLAUDE_MD).is_some() {
        steps.push(NextStep::AddClaudeMdSection);
    }
    match pending(SETTINGS) {
        Some(false) => steps.push(NextStep::MergeSettings),
        Some(true) => steps.push(NextStep::ReviewSettings),
        None => {}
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

#[derive(Default)]
struct Counts {
    added: usize,
    appended: usize,
    merged: usize,
    unchanged: usize,
    conflict: usize,
    manual: usize,
    skipped: usize,
    failed: usize,
}

impl Counts {
    /// added, skipped and failed always; the merge counts only when non-zero.
    fn summary(&self) -> Vec<String> {
        let mut parts = vec![format!("{} added", self.added)];
        for (count, name) in [
            (self.appended, "appended"),
            (self.merged, "merged"),
            (self.unchanged, "unchanged"),
            (self.conflict, "conflict"),
            (self.manual, "manual"),
        ] {
            if count > 0 {
                parts.push(format!("{count} {name}"));
            }
        }
        parts.push(format!("{} skipped", self.skipped));
        parts.push(format!("{} failed", self.failed));
        let counts = parts.join(", ");
        // A merge rewrites the settings file, so "nothing was overwritten"
        // would be false; an append never rewrites existing bytes. The longer
        // sentence goes on its own line to stay within 72 columns.
        if self.merged > 0 {
            vec![
                format!("Done: {counts}."),
                "Your existing values were kept; the merged file was reformatted.".to_owned(),
            ]
        } else {
            vec![format!("Done: {counts}. Nothing was overwritten.")]
        }
    }
}

fn render_rich(results: &[FileResult], style: &Style, dir: &Path) -> Report {
    let mut report = Report {
        stdout: style.banner(),
        stderr: Vec::new(),
        stdout_head: 0,
    };
    let mut counts = Counts::default();
    for result in results {
        let path = result.path;
        let line = |glyph: Glyph, text: String| format!("{} {text}", style.glyph(glyph));
        match &result.outcome {
            Outcome::Added => {
                counts.added += 1;
                report
                    .stdout
                    .push(line(Glyph::Added, format!("added: {path}")));
            }
            Outcome::Skipped(detection) => {
                counts.skipped += 1;
                report
                    .stdout
                    .push(line(Glyph::Skipped, format!("skipped (exists): {path}")));
                report.stdout.push(
                    if *detection == Detection::Present && is_mergeable(path) {
                        "    left unchanged; looks already configured"
                    } else {
                        "    left unchanged"
                    }
                    .to_owned(),
                );
            }
            Outcome::Appended => {
                counts.appended += 1;
                report
                    .stdout
                    .push(line(Glyph::Added, format!("appended: {path}")));
                report.stdout.push(
                    "    maestro section added at the end; existing text untouched".to_owned(),
                );
            }
            Outcome::Merged => {
                counts.merged += 1;
                report
                    .stdout
                    .push(line(Glyph::Added, format!("merged: {path}")));
                report.stdout.push(
                    "    added the missing keys, kept yours; file was reformatted".to_owned(),
                );
            }
            Outcome::Unchanged => {
                counts.unchanged += 1;
                report
                    .stdout
                    .push(line(Glyph::Skipped, format!("unchanged: {path}")));
                report
                    .stdout
                    .push("    looks already configured; nothing to do".to_owned());
            }
            Outcome::Conflict(keys) => {
                counts.conflict += 1;
                report
                    .stdout
                    .push(line(Glyph::Warn, format!("conflict: {path}")));
                report
                    .stdout
                    .push(format!("    {}; left unchanged", conflict_text(keys)));
            }
            Outcome::Manual(reason) => {
                counts.manual += 1;
                report
                    .stdout
                    .push(line(Glyph::Warn, format!("manual: {path}")));
                report
                    .stdout
                    .push(format!("    not merged ({reason}); left unchanged"));
            }
            Outcome::Failed(error) => {
                counts.failed += 1;
                report.stderr.push(line(
                    Glyph::Failed,
                    format!("failed: {path}: {}", failed_text(error)),
                ));
            }
        }
    }
    report.stdout_head = report.stdout.len();
    // The banner already ends with a blank line; do not stack a second one.
    if report.stdout.last().is_some_and(|line| !line.is_empty()) {
        report.stdout.push(String::new());
    }
    report.stdout.extend(counts.summary());
    report.stdout.push(String::new());

    let steps = next_steps(results);
    let modified = counts.appended + counts.merged > 0;
    report.stdout.push(if steps.len() > 1 && !modified {
        "Next steps (your files were left untouched)".to_owned()
    } else {
        "Next steps".to_owned()
    });
    for (number, step) in steps.iter().enumerate() {
        report.stdout.extend(step_lines(number + 1, step, dir));
    }
    let offer_merge = results
        .iter()
        .any(|r| is_mergeable(r.path) && matches!(r.outcome, Outcome::Skipped(Detection::Missing)));
    if offer_merge {
        report.stdout.push(String::new());
        report.stdout.push(format!(
            "  Or let maestro do the steps above: {}",
            merge_command(dir)
        ));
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
        NextStep::ReviewSettings => vec![
            format!(
                "  {number}. Review {} (your values differ; left unchanged):",
                shell_word(&in_dir(dir, SETTINGS))
            ),
            "       maestro print settings".to_owned(),
        ],
        NextStep::FixFailures => vec![
            format!("  {number}. Fix the cause above, then re-run `maestro add claude-tmux`."),
            "     Existing files are left unchanged unless you pass --merge.".to_owned(),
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
        let report = render_test(&[result("docs/x.md", Outcome::Skipped(Detection::Missing))]);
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
            result("a", Outcome::Skipped(Detection::Missing)),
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
        let report = render_test(&[result(CLAUDE_MD, Outcome::Skipped(Detection::Missing))]);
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
        let report = render_test(&[result(SETTINGS, Outcome::Skipped(Detection::Missing))]);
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
            result(SETTINGS, Outcome::Skipped(Detection::Missing)),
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
            result(CLAUDE_MD, Outcome::Skipped(Detection::Missing)),
            result("docs/x.md", Outcome::Added),
            result(SETTINGS, Outcome::Skipped(Detection::Missing)),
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
        let report = render_test(&[result("docs/x.md", Outcome::Skipped(Detection::Missing))]);
        assert_eq!(report.stdout.len(), 1);
    }

    #[test]
    fn claude_md_without_a_section_uses_the_whole_file() {
        let files = [TemplateFile {
            path: CLAUDE_MD,
            contents: "plain\n",
        }];
        let report = render_with(
            &[result(CLAUDE_MD, Outcome::Skipped(Detection::Missing))],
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
                result(CLAUDE_MD, Outcome::Skipped(Detection::Missing)),
                result(SETTINGS, Outcome::Skipped(Detection::Missing)),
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
            result(CLAUDE_MD, Outcome::Skipped(Detection::Missing)),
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
            result("b", Outcome::Skipped(Detection::Missing)),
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
            result("b", Outcome::Skipped(Detection::Missing)),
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
                    result("a", Outcome::Skipped(Detection::Missing)),
                    result("b", Outcome::Skipped(Detection::Missing)),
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
            result("docs/x.md", Outcome::Skipped(Detection::Missing)),
            failed("y"),
        ]);
        assert!(none.stdout.iter().any(|l| l == "Next steps"));
        assert!(!none.stdout.iter().any(|l| l.contains("maestro print")));

        let md = rich(&[result(CLAUDE_MD, Outcome::Skipped(Detection::Missing))]);
        assert!(md.stdout.iter().any(|l| l == untouched));
        assert!(
            md.stdout
                .iter()
                .any(|l| l.ends_with("claude-md >> CLAUDE.md"))
        );
        assert!(!md.stdout.iter().any(|l| l.contains("print settings")));

        let settings = rich(&[result(SETTINGS, Outcome::Skipped(Detection::Missing))]);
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
            result(CLAUDE_MD, Outcome::Skipped(Detection::Missing)),
            result(SETTINGS, Outcome::Skipped(Detection::Missing)),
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
                "  Or let maestro do the steps above: maestro add claude-tmux --merge",
            ]
        );
    }

    #[test]
    fn rich_never_dumps_the_snippets() {
        let report = rich(&[
            result(CLAUDE_MD, Outcome::Skipped(Detection::Missing)),
            result(SETTINGS, Outcome::Skipped(Detection::Missing)),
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
                result(CLAUDE_MD, Outcome::Skipped(Detection::Missing)),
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
            result(CLAUDE_MD, Outcome::Skipped(Detection::Missing)),
            result(SETTINGS, Outcome::Skipped(Detection::Missing)),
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
                    result(CLAUDE_MD, Outcome::Skipped(Detection::Missing)),
                    result(SETTINGS, Outcome::Skipped(Detection::Missing)),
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
            &[result(CLAUDE_MD, Outcome::Skipped(Detection::Missing))],
        );
        assert!(report.stdout.iter().any(|l| l.ends_with(">> CLAUDE.md")));
        let report = rich_in(
            "a\x1b[31mb",
            &[result(CLAUDE_MD, Outcome::Skipped(Detection::Missing))],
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
                    &[result(file.path, Outcome::Skipped(Detection::Missing))],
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
            result(SETTINGS, Outcome::Skipped(Detection::Missing)),
            failed("c"),
        ]);
        let text = report.stdout.join("\n");
        assert!(
            text.contains("  2. Fix the cause above, then re-run `maestro add claude-tmux`.\n"),
            "{text}"
        );
        assert!(text.contains("Existing files are left unchanged unless you pass --merge."));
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
        let both = rich(&[result(CLAUDE_MD, Outcome::Skipped(Detection::Missing))]);
        assert!(
            both.stdout
                .iter()
                .any(|l| l == "  2. Then check tmux with `maestro doctor`.")
        );
    }

    // ---- --merge outcomes and detection ----

    use crate::install::ManualReason;

    fn conflict(keys: &[&str]) -> Outcome {
        Outcome::Conflict(keys.iter().map(|k| (*k).to_owned()).collect())
    }

    fn present(path: &'static str) -> FileResult {
        result(path, Outcome::Skipped(Detection::Present))
    }

    fn all_merge_outcomes() -> Vec<FileResult> {
        vec![
            result(CLAUDE_MD, Outcome::Appended),
            result(SETTINGS, Outcome::Merged),
        ]
    }

    #[test]
    fn plain_merge_lines_are_the_stable_prefixes() {
        let report = render_test(&all_merge_outcomes());
        assert_eq!(
            report.stdout,
            ["appended: CLAUDE.md", "merged: .claude/settings.local.json"]
        );
        let report = render_test(&[
            result(CLAUDE_MD, Outcome::Unchanged),
            result(SETTINGS, Outcome::Unchanged),
        ]);
        assert_eq!(
            report.stdout,
            [
                "unchanged: CLAUDE.md",
                "unchanged: .claude/settings.local.json"
            ]
        );
    }

    #[test]
    fn plain_conflict_names_keys_and_explains_by_hand() {
        let report = render_test(&[result(SETTINGS, conflict(&["teammateMode"]))]);
        assert_eq!(
            report.stdout[0],
            "conflict: .claude/settings.local.json: teammateMode is already set to a different value; left unchanged"
        );
        assert!(report.stdout[2].contains("Your value differs from the template"));
        assert!(report.stdout.contains(&"{".to_owned()));
        assert_eq!(
            report.stdout.last().unwrap(),
            "manual steps remain: 1 file(s) (see above)"
        );
        let two = render_test(&[result(SETTINGS, conflict(&["a", "env.B"]))]);
        assert!(two.stdout[0].contains("a, env.B are already set to different values"));
    }

    #[test]
    fn plain_manual_prints_reason_and_the_legacy_nag() {
        let report = render_test(&[result(SETTINGS, Outcome::Manual(ManualReason::Symlink))]);
        assert_eq!(
            report.stdout[0],
            "manual: .claude/settings.local.json: symlink; left unchanged"
        );
        assert!(report.stdout.contains(
            &".claude/settings.local.json exists and was left unchanged. If it lacks these keys, merge:"
                .to_owned()
        ));
        assert_eq!(
            report.stdout.last().unwrap(),
            "manual steps remain: 1 file(s) (see above)"
        );
    }

    #[test]
    fn no_manual_steps_line_without_conflict_or_manual() {
        for results in [
            all_merge_outcomes(),
            vec![result(SETTINGS, Outcome::Skipped(Detection::Missing))],
            vec![present(CLAUDE_MD)],
        ] {
            let report = render_test(&results);
            assert!(
                !report
                    .stdout
                    .iter()
                    .any(|l| l.contains("manual steps remain"))
            );
        }
    }

    #[test]
    fn plain_present_replaces_the_nag_with_one_hedged_line() {
        let report = render_test(&[present(CLAUDE_MD), present(SETTINGS)]);
        assert_eq!(
            report.stdout,
            [
                "skipped (exists): CLAUDE.md",
                "skipped (exists): .claude/settings.local.json",
                "",
                "CLAUDE.md exists and looks already configured; left unchanged.",
                ".claude/settings.local.json exists and looks already configured; left unchanged.",
            ]
        );
    }

    #[test]
    fn plain_unknown_and_missing_are_the_legacy_nag_and_never_say_configured() {
        for detection in [Detection::Missing, Detection::Unknown] {
            let report = render_test(&[result(CLAUDE_MD, Outcome::Skipped(detection))]);
            let text = report.stdout.join("\n");
            assert!(
                text.contains("CLAUDE.md exists and was left unchanged. If it lacks this, add:")
            );
            assert!(!text.contains("configured"));
            assert!(!text.contains("--merge"));
        }
    }

    #[test]
    fn present_docs_file_gets_no_configured_claim() {
        let report = render_test(&[present("docs/x.md")]);
        assert_eq!(report.stdout, ["skipped (exists): docs/x.md"]);
        let rich = rich(&[present("docs/x.md")]);
        assert!(!rich.stdout.join("\n").contains("configured"));
    }

    #[test]
    fn plain_never_has_escape_codes_for_merge_outcomes() {
        let report = render_test(&[
            result(CLAUDE_MD, Outcome::Appended),
            result(SETTINGS, conflict(&["k"])),
        ]);
        assert!(!report.stdout.join("").contains('\x1b'));
    }

    #[test]
    fn failed_text_has_control_characters_neutralised() {
        let report = render_test(&[result(
            "a",
            Outcome::Failed(io::Error::other("bad \x1b[2J dir")),
        )]);
        assert_eq!(report.stderr, ["failed: a: bad ?[2J dir"]);
        let rich = rich(&[result(
            "a",
            Outcome::Failed(io::Error::other("bad \x1b[2J dir")),
        )]);
        assert!(!rich.stderr.join("").contains('\x1b'));
    }

    #[test]
    fn rich_second_run_notes_configured_and_keeps_the_legacy_summary() {
        let report = rich(&[
            present(CLAUDE_MD),
            present(SETTINGS),
            result("docs/x.md", Outcome::Skipped(Detection::Unknown)),
        ]);
        let lines = without_banner(&report.stdout);
        assert_eq!(
            lines,
            [
                "- skipped (exists): CLAUDE.md",
                "    left unchanged; looks already configured",
                "- skipped (exists): .claude/settings.local.json",
                "    left unchanged; looks already configured",
                "- skipped (exists): docs/x.md",
                "    left unchanged",
                "",
                "Done: 0 added, 3 skipped, 0 failed. Nothing was overwritten.",
                "",
                "Next steps",
                "  1. Check tmux with `maestro doctor`.",
            ]
        );
    }

    #[test]
    fn rich_merge_success_summary_is_truthful() {
        let mut results = all_merge_outcomes();
        results.push(result("docs/x.md", Outcome::Added));
        let report = rich(&results);
        let text = report.stdout.join("\n");
        assert!(text.contains(
            "+ appended: CLAUDE.md\n    maestro section added at the end; existing text untouched"
        ));
        assert!(text.contains("+ merged: .claude/settings.local.json\n    added the missing keys, kept yours; file was reformatted"));
        assert!(text.contains(
            "Done: 1 added, 1 appended, 1 merged, 0 skipped, 0 failed.\nYour existing values were kept; the merged file was reformatted."
        ));
        assert!(!text.contains("Nothing was overwritten"));
        assert!(text.contains("\nNext steps\n  1. Check tmux with `maestro doctor`."));
        assert!(!text.contains("left untouched"));
    }

    #[test]
    fn rich_append_only_keeps_nothing_overwritten_which_is_true() {
        let report = rich(&[result(CLAUDE_MD, Outcome::Appended)]);
        assert!(
            report
                .stdout
                .iter()
                .any(|l| l.ends_with("Nothing was overwritten."))
        );
        assert!(report.stdout.iter().any(|l| l.contains("1 appended")));
    }

    #[test]
    fn rich_second_merge_run_shows_unchanged() {
        let report = rich(&[
            result(CLAUDE_MD, Outcome::Unchanged),
            result(SETTINGS, Outcome::Unchanged),
        ]);
        let text = report.stdout.join("\n");
        assert!(
            text.contains("- unchanged: CLAUDE.md\n    looks already configured; nothing to do")
        );
        assert!(
            text.contains(
                "Done: 0 added, 2 unchanged, 0 skipped, 0 failed. Nothing was overwritten."
            )
        );
        assert!(text.contains("\nNext steps\n  1. Check tmux"));
    }

    #[test]
    fn rich_conflict_warns_and_asks_for_a_review() {
        let report = rich(&[
            result(CLAUDE_MD, Outcome::Appended),
            result(SETTINGS, conflict(&["teammateMode"])),
        ]);
        let lines = without_banner(&report.stdout);
        assert_eq!(
            lines,
            [
                "+ appended: CLAUDE.md",
                "    maestro section added at the end; existing text untouched",
                "! conflict: .claude/settings.local.json",
                "    teammateMode is already set to a different value; left unchanged",
                "",
                "Done: 0 added, 1 appended, 1 conflict, 0 skipped, 0 failed. Nothing was overwritten.",
                "",
                "Next steps",
                "  1. Review .claude/settings.local.json (your values differ; left unchanged):",
                "       maestro print settings",
                "  2. Then check tmux with `maestro doctor`.",
            ]
        );
    }

    #[test]
    fn rich_manual_fallback_gives_the_manual_step() {
        let report = rich(&[
            result(CLAUDE_MD, Outcome::Unchanged),
            result(SETTINGS, Outcome::Manual(ManualReason::NotUtf8)),
        ]);
        let text = report.stdout.join("\n");
        assert!(text.contains("! manual: .claude/settings.local.json\n    not merged (not valid UTF-8); left unchanged"));
        assert!(text.contains("1 manual"));
        assert!(
            text.contains("  1. Merge these keys into .claude/settings.local.json (keep yours):")
        );
        assert!(!text.contains("claude-md >>"));
        assert!(!text.contains("Or let maestro"));
    }

    #[test]
    fn rich_mixed_run_shows_every_count_and_stderr_failure() {
        let report = rich(&[result(CLAUDE_MD, Outcome::Appended), failed(SETTINGS)]);
        assert!(report.stdout.iter().any(|l| l.starts_with(
            "Done: 0 added, 1 appended, 0 skipped, 1 failed. Nothing was overwritten."
        )));
        assert_eq!(report.stderr, [format!("x failed: {SETTINGS}: boom")]);
        assert!(report.stdout.join("\n").contains("Fix the cause above"));
    }

    #[test]
    fn rich_offers_merge_only_for_detected_missing_and_quotes_dir() {
        let report = rich_in(
            "it's here",
            &[result(CLAUDE_MD, Outcome::Skipped(Detection::Missing))],
        );
        assert_eq!(
            report.stdout.last().unwrap(),
            "  Or let maestro do the steps above: maestro add claude-tmux --dir 'it'\\''s here' --merge"
        );
        for detection in [Detection::Unknown, Detection::Present] {
            let report = rich(&[result(CLAUDE_MD, Outcome::Skipped(detection))]);
            assert!(!report.stdout.join("\n").contains("Or let maestro"));
        }
        let hostile = rich_in(
            "a\x1b[31m",
            &[result(CLAUDE_MD, Outcome::Skipped(Detection::Missing))],
        );
        assert!(!hostile.stdout.join("").contains('\x1b'));
    }

    #[test]
    fn warn_glyph_is_used_for_conflict_and_manual() {
        let report = rich(&[result(SETTINGS, conflict(&["k"]))]);
        assert!(
            report
                .stdout
                .iter()
                .any(|l| l == "! conflict: .claude/settings.local.json")
        );
    }
}
