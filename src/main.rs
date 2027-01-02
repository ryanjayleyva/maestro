mod cli;
mod detect;
mod doctor;
mod error;
mod install;
mod report;
mod style;
mod template;

use cli::{ColorChoice, Command, Parsed};
use error::Error;
use install::Outcome;
use std::ffi::OsStr;
use std::io::{self, ErrorKind, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use style::{Glyph, Paint, Style};
use template::{Template, TemplateFile};

/// What the process environment says about the terminal. This is the only
/// place the environment and terminals are read; everything else is pure.
struct Terminal {
    stdout_is_tty: bool,
    stderr_is_tty: bool,
    no_color: bool,
    no_ansi: bool,
}

impl Terminal {
    fn read() -> Terminal {
        let no_color = no_color_requested(std::env::var_os("NO_COLOR").as_deref());
        let term_is_dumb = std::env::var_os("TERM").is_some_and(|value| value == "dumb");
        // Legacy Windows consoles do not render escape codes; Windows Terminal sets WT_SESSION.
        let legacy_windows = cfg!(windows) && std::env::var_os("WT_SESSION").is_none();
        Terminal {
            stdout_is_tty: io::stdout().is_terminal(),
            stderr_is_tty: io::stderr().is_terminal(),
            no_color,
            no_ansi: term_is_dumb || legacy_windows,
        }
    }

    fn stdout_style(&self, choice: ColorChoice) -> Style {
        Style::detect(choice, self.stdout_is_tty, self.no_color, self.no_ansi)
    }

    fn stderr_style(&self, choice: ColorChoice) -> Style {
        Style::detect(choice, self.stderr_is_tty, self.no_color, self.no_ansi)
    }
}

/// `NO_COLOR` counts only when it is set to something (no-color.org).
fn no_color_requested(value: Option<&OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

fn main() -> ExitCode {
    let terminal = Terminal::read();
    let parsed = cli::parse(std::env::args_os().skip(1));
    // A usage error has no `--color` to honor, so its message follows the terminal.
    let choice = parsed.as_ref().map_or(ColorChoice::Auto, |p| p.color);
    match parsed.and_then(|parsed| run(parsed, &terminal)) {
        Ok(code) => code,
        Err(error) => {
            let style = terminal.stderr_style(choice);
            // Best effort: there is nowhere left to report a failure to write this.
            let _ = emit(&mut io::stderr().lock(), &error_lines(&error, &style));
            ExitCode::FAILURE
        }
    }
}

fn run(parsed: Parsed, terminal: &Terminal) -> Result<ExitCode, Error> {
    let stdout_style = terminal.stdout_style(parsed.color);
    match parsed.command {
        Command::Add {
            template,
            dir,
            merge,
        } => add(template, &dir, merge, &stdout_style),
        Command::Doctor => Ok(doctor(&stdout_style)),
        Command::Print { template, file } => Ok(print(template, file)),
    }
}

fn add(template: &Template, dir: &Path, merge: bool, style: &Style) -> Result<ExitCode, Error> {
    let results = install::install(template, dir, merge)?;

    // One render covers both streams, so `failed:` lines on stderr follow the
    // stdout style; the banner only ever lands in the stdout half.
    let report = report::render(template, &results, style, dir);
    let (head, tail) = report.stdout.split_at(report.stdout_head);
    let mut output_failed = emit(&mut io::stdout().lock(), head);
    output_failed |= emit(&mut io::stderr().lock(), &report.stderr);
    output_failed |= emit(&mut io::stdout().lock(), tail);

    let failed = output_failed
        || results
            .iter()
            .any(|result| matches!(result.outcome, Outcome::Failed(_)));
    Ok(exit_code(failed))
}

fn doctor(style: &Style) -> ExitCode {
    let findings = doctor::check();
    // The report goes to stdout even when unhealthy: it is doctor's normal output.
    let output_failed = emit(&mut io::stdout().lock(), &doctor::render(&findings, style));
    exit_code(output_failed || !findings.is_healthy())
}

/// Only the raw template text, never decorated, so `>>` into a file is safe.
fn print(template: &Template, file: &TemplateFile) -> ExitCode {
    let lines = report::render_print(template, file);
    let output_failed = emit(&mut io::stdout().lock(), &lines);
    exit_code(output_failed)
}

fn exit_code(failed: bool) -> ExitCode {
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Plain: exactly `maestro: <message>`. Rich: a glyph and, where a next step is
/// known, a hint line. Errors are red and hints dim when color is on. The
/// message is split into physical lines so a multi-line usage error resets its
/// color on each line; control characters in user-supplied text become `?` so
/// they cannot smuggle in their own escape sequences.
fn error_lines(error: &Error, style: &Style) -> Vec<String> {
    let message = error.to_string();
    let mut parts = message.lines();
    let head = parts.next().unwrap_or("");
    if !style.rich {
        let mut lines = vec![format!("maestro: {}", report::clean(head))];
        lines.extend(parts.map(report::clean));
        return lines;
    }
    let glyph = style.glyph(Glyph::Failed);
    let mut lines = vec![style.paint(
        Paint::Error,
        &format!("{glyph} maestro: {}", report::clean(head)),
    )];
    lines.extend(parts.map(|part| style.paint(Paint::Error, &report::clean(part))));
    if let Some(hint) = hint(error) {
        let hint = format!(
            "{} hint: {}",
            style.glyph(Glyph::Next),
            report::clean(&hint)
        );
        lines.push(style.paint(Paint::Hint, &hint));
    }
    lines
}

fn hint(error: &Error) -> Option<String> {
    match error {
        // The usage text is already part of the message.
        Error::Usage(_) => None,
        Error::TargetNotFound(_) => {
            Some("create the directory first, or pass an existing one with --dir <path>".to_owned())
        }
        Error::TargetNotDirectory(_) => {
            Some("--dir must point to your project folder, not a file".to_owned())
        }
        Error::Io { path, .. } => Some(format!(
            "check that you can read and write {}",
            path.display()
        )),
    }
}

/// `println!` panics on a closed pipe (`maestro add ... | head -0`); the files are
/// already written by now, so a closed pipe is a quiet stop, not a failure.
/// Returns whether a real write error happened.
fn emit(out: &mut impl Write, lines: &[String]) -> bool {
    let written = lines.iter().try_for_each(|line| writeln!(out, "{line}"));
    match written {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => {
            // Best effort: the stream that failed may be the one we report on.
            let _ = writeln!(io::stderr(), "maestro: cannot write output: {error}");
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const RICH: Style = Style {
        rich: true,
        color: false,
    };

    fn terminal(stdout_is_tty: bool, no_color: bool) -> Terminal {
        Terminal {
            stdout_is_tty,
            stderr_is_tty: false,
            no_color,
            no_ansi: false,
        }
    }

    #[test]
    fn plain_errors_are_exactly_the_legacy_line() {
        let error = Error::TargetNotFound(PathBuf::from("/nope"));
        assert_eq!(
            error_lines(&error, &Style::plain()),
            ["maestro: target directory not found: /nope"]
        );
    }

    #[test]
    fn rich_errors_get_a_glyph_and_a_hint_without_ansi() {
        let error = Error::TargetNotFound(PathBuf::from("/nope"));
        let lines = error_lines(&error, &RICH);
        assert_eq!(lines[0], "x maestro: target directory not found: /nope");
        assert!(lines[1].starts_with("> hint: create the directory first"));
        assert!(lines.iter().all(|line| !line.contains('\x1b')));
    }

    #[test]
    fn rich_errors_with_color_are_red_with_a_dim_hint() {
        let style = Style {
            rich: true,
            color: true,
        };
        let error = Error::TargetNotDirectory(PathBuf::from("f"));
        assert_eq!(
            error_lines(&error, &style),
            [
                style.paint(Paint::Error, "x maestro: target is not a directory: f"),
                style.paint(
                    Paint::Hint,
                    "> hint: --dir must point to your project folder, not a file"
                ),
            ]
        );
    }

    #[test]
    fn usage_errors_are_red_per_line_and_only_the_first_has_the_prefix() {
        let style = Style {
            rich: true,
            color: true,
        };
        let error = Error::Usage("bad arg\nusage: maestro doctor\n  run it".to_owned());
        let lines = error_lines(&error, &style);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], style.paint(Paint::Error, "x maestro: bad arg"));
        assert_eq!(lines[1], style.paint(Paint::Error, "usage: maestro doctor"));
        assert_eq!(lines[2], style.paint(Paint::Error, "  run it"));
        assert!(lines.iter().all(|line| !line.contains('\n')));
    }

    #[test]
    fn control_characters_in_error_text_are_replaced() {
        let style = Style {
            rich: true,
            color: true,
        };
        let error = Error::TargetNotFound(PathBuf::from("a\x1b[31mb"));
        let lines = error_lines(&error, &style);
        assert_eq!(
            lines[0],
            style.paint(
                Paint::Error,
                "x maestro: target directory not found: a?[31mb"
            )
        );
        // Only the palette's own start and reset remain.
        assert_eq!(lines[0].matches('\x1b').count(), 2);
    }

    #[test]
    fn plain_errors_replace_control_characters() {
        let error = Error::TargetNotFound(PathBuf::from("a\x1b[31mb"));
        assert_eq!(
            error_lines(&error, &Style::plain()),
            ["maestro: target directory not found: a?[31mb"]
        );
    }

    #[test]
    fn io_hint_names_the_path_and_usage_has_none() {
        let io_error = Error::Io {
            path: PathBuf::from("/p"),
            source: io::Error::from(ErrorKind::PermissionDenied),
        };
        assert_eq!(
            hint(&io_error).as_deref(),
            Some("check that you can read and write /p")
        );
        assert!(hint(&Error::Usage("x".to_owned())).is_none());
        assert_eq!(error_lines(&Error::Usage("x".to_owned()), &RICH).len(), 1);
    }

    #[test]
    fn only_a_non_empty_no_color_disables_color() {
        assert!(!no_color_requested(None));
        assert!(!no_color_requested(Some(OsStr::new(""))));
        assert!(no_color_requested(Some(OsStr::new("1"))));
    }

    #[test]
    fn each_stream_gets_its_own_style() {
        let terminal = Terminal {
            stdout_is_tty: true,
            stderr_is_tty: false,
            no_color: false,
            no_ansi: false,
        };
        assert!(terminal.stdout_style(ColorChoice::Auto).rich);
        assert_eq!(terminal.stderr_style(ColorChoice::Auto), Style::plain());
        assert!(terminal.stderr_style(ColorChoice::Always).color);
    }

    #[test]
    fn no_color_keeps_the_layout_and_never_forces_plain() {
        let style = terminal(true, true).stdout_style(ColorChoice::Auto);
        assert!(style.rich && !style.color);
        assert_eq!(
            terminal(true, true).stdout_style(ColorChoice::Never),
            Style::plain()
        );
    }

    struct FailWith(ErrorKind);

    impl Write for FailWith {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(self.0))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn lines() -> Vec<String> {
        vec!["added: CLAUDE.md".to_owned()]
    }

    #[test]
    fn closed_pipe_is_not_a_failure() {
        assert!(!emit(&mut FailWith(ErrorKind::BrokenPipe), &lines()));
    }

    #[test]
    fn other_write_errors_are_a_failure() {
        assert!(emit(&mut FailWith(ErrorKind::StorageFull), &lines()));
    }

    #[test]
    fn successful_write_is_not_a_failure() {
        assert!(!emit(&mut Vec::new(), &lines()));
    }
}
