//! `maestro doctor`: checks that this machine can run the claude-tmux setup.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::process::Command;

use crate::style::{Glyph, Paint, Style};

#[derive(Debug, PartialEq, Eq)]
pub enum Tmux {
    /// `tmux -V` ran; `version` is its sanitized first line (may be empty).
    Found {
        version: String,
    },
    NotFound,
    /// tmux exists on `PATH` but could not be run, or reported an error.
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Findings {
    pub tmux: Tmux,
    pub inside_session: bool,
}

impl Findings {
    /// Whether the setup can work. Being outside a tmux session is fine: it is
    /// only where Claude Code should be started from.
    pub fn is_healthy(&self) -> bool {
        matches!(self.tmux, Tmux::Found { .. })
    }
}

pub fn check() -> Findings {
    Findings {
        tmux: probe_tmux(),
        inside_session: inside_session(std::env::var_os("TMUX").as_deref()),
    }
}

/// Runs `tmux -V` with fixed arguments and no shell. A hung tmux would block
/// here; that is accepted for V1 (real `tmux -V` returns at once).
fn probe_tmux() -> Tmux {
    match Command::new("tmux").arg("-V").output() {
        Ok(output) if output.status.success() => Tmux::Found {
            version: clean_version(&String::from_utf8_lossy(&output.stdout)),
        },
        Ok(output) => Tmux::Failed(format!("`tmux -V` failed ({})", output.status)),
        Err(error) if error.kind() == ErrorKind::NotFound => Tmux::NotFound,
        Err(error) => Tmux::Failed(format!("cannot run tmux: {error}")),
    }
}

const MAX_VERSION_LEN: usize = 64;

/// Keeps the first line of `tmux -V` output, drops control characters (such as
/// ESC) and caps the length, so an odd `tmux` on `PATH` cannot flood or steer
/// the terminal.
fn clean_version(raw: &str) -> String {
    raw.lines()
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_VERSION_LEN)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// tmux sets `TMUX` in every session it starts. Only whether it is set matters;
/// its value is never printed.
fn inside_session(tmux_var: Option<&OsStr>) -> bool {
    tmux_var.is_some_and(|value| !value.is_empty())
}

/// Lines to print, without trailing newlines. Plain output is the stable,
/// script-readable form; rich output adds a banner, glyphs and `Next:` lines.
pub fn render(findings: &Findings, style: &Style) -> Vec<String> {
    if !style.rich {
        return plain_lines(findings);
    }
    let mut lines = style.banner();
    lines.extend(rich_lines(findings, style));
    lines
}

fn tmux_line(tmux: &Tmux) -> String {
    match tmux {
        Tmux::Found { version } if version.is_empty() => "tmux: found".to_owned(),
        Tmux::Found { version } => format!("tmux: found ({version})"),
        Tmux::NotFound => "tmux: not found on PATH".to_owned(),
        Tmux::Failed(reason) => format!("tmux: {reason}"),
    }
}

fn session_line(inside_session: bool) -> &'static str {
    if inside_session {
        "session: inside tmux"
    } else {
        "session: not inside tmux"
    }
}

fn hint_line(tmux: &Tmux) -> Option<&'static str> {
    match tmux {
        Tmux::Found { .. } => None,
        Tmux::NotFound => Some("hint: install tmux, then run `maestro doctor` again"),
        Tmux::Failed(_) => Some("hint: check that tmux works, then run `maestro doctor` again"),
    }
}

/// The single most useful next action, or `None` when nothing is left to do.
fn next_line(findings: &Findings) -> Option<&'static str> {
    match &findings.tmux {
        Tmux::NotFound => Some(
            "Next: install tmux (macOS: brew install tmux; Debian/Ubuntu: sudo apt install tmux), then run `maestro doctor` again.",
        ),
        Tmux::Failed(_) => Some(
            "Next: run `tmux -V` yourself to see the error, fix it, then run `maestro doctor` again.",
        ),
        Tmux::Found { .. } if !findings.inside_session => {
            Some("Next: run `tmux new -s work`, then start `claude` there.")
        }
        Tmux::Found { .. } => None,
    }
}

fn plain_lines(findings: &Findings) -> Vec<String> {
    let mut lines = vec![
        tmux_line(&findings.tmux),
        session_line(findings.inside_session).to_owned(),
    ];
    lines.extend(hint_line(&findings.tmux).map(str::to_owned));
    lines
}

fn rich_lines(findings: &Findings, style: &Style) -> Vec<String> {
    let tmux_glyph = if findings.is_healthy() {
        Glyph::Ok
    } else {
        Glyph::Failed
    };
    let session_glyph = if findings.inside_session {
        Glyph::Ok
    } else {
        Glyph::Skipped
    };
    let tmux = format!("{} {}", style.glyph(tmux_glyph), tmux_line(&findings.tmux));
    let tmux = if findings.is_healthy() {
        tmux
    } else {
        style.paint(Paint::Error, &tmux)
    };
    let mut lines = vec![
        tmux,
        format!(
            "{} {}",
            style.glyph(session_glyph),
            session_line(findings.inside_session)
        ),
    ];
    let next = style.glyph(Glyph::Next);
    if let Some(hint) = hint_line(&findings.tmux) {
        lines.push(style.paint(Paint::Hint, &format!("{next} {hint}")));
    }
    if let Some(step) = next_line(findings) {
        // A healthy run has only this line, so it is set apart from the findings.
        if findings.is_healthy() {
            lines.push(String::new());
        }
        lines.push(style.paint(Paint::Hint, &format!("{next} {step}")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_plain(findings: &Findings) -> Vec<String> {
        render(findings, &Style::plain())
    }

    fn rich() -> Style {
        Style {
            rich: true,
            color: false,
        }
    }

    fn found(version: &str, inside_session: bool) -> Findings {
        Findings {
            tmux: Tmux::Found {
                version: version.to_owned(),
            },
            inside_session,
        }
    }

    #[test]
    fn unset_or_empty_tmux_var_is_outside_a_session() {
        assert!(!inside_session(None));
        assert!(!inside_session(Some(OsStr::new(""))));
    }

    #[test]
    fn set_tmux_var_is_inside_a_session() {
        assert!(inside_session(Some(OsStr::new(
            "/tmp/tmux-501/default,1234,0"
        ))));
    }

    #[test]
    fn tmux_found_outside_a_session() {
        assert_eq!(
            render_plain(&found("tmux 3.4", false)),
            ["tmux: found (tmux 3.4)", "session: not inside tmux"]
        );
    }

    #[test]
    fn tmux_found_inside_a_session() {
        assert_eq!(
            render_plain(&found("tmux 3.4", true)),
            ["tmux: found (tmux 3.4)", "session: inside tmux"]
        );
    }

    #[test]
    fn tmux_found_without_a_version() {
        assert_eq!(render_plain(&found("", false))[0], "tmux: found");
    }

    #[test]
    fn tmux_missing_is_reported_with_a_hint() {
        let findings = Findings {
            tmux: Tmux::NotFound,
            inside_session: false,
        };
        let lines = render_plain(&findings);
        assert_eq!(lines[0], "tmux: not found on PATH");
        assert!(lines.last().unwrap().starts_with("hint: install tmux"));
    }

    #[test]
    fn tmux_failure_shows_the_reason() {
        let findings = Findings {
            tmux: Tmux::Failed("cannot run tmux: permission denied".to_owned()),
            inside_session: false,
        };
        assert_eq!(
            render_plain(&findings)[0],
            "tmux: cannot run tmux: permission denied"
        );
    }

    #[test]
    fn broken_tmux_does_not_get_an_install_hint() {
        let findings = Findings {
            tmux: Tmux::Failed("cannot run tmux: permission denied".to_owned()),
            inside_session: false,
        };
        let lines = render_plain(&findings);
        assert!(lines.last().unwrap().starts_with("hint:"));
        assert!(!lines.join("\n").contains("install"), "{lines:?}");
    }

    #[test]
    fn version_keeps_only_the_first_line() {
        assert_eq!(clean_version("tmux 3.4\nsecond line\n"), "tmux 3.4");
    }

    #[test]
    fn version_drops_control_characters() {
        assert_eq!(clean_version("tmux \x1b[31m3.4\x07"), "tmux [31m3.4");
    }

    #[test]
    fn version_is_capped() {
        let long = "x".repeat(10_000);
        assert_eq!(clean_version(&long).len(), MAX_VERSION_LEN);
    }

    #[test]
    fn empty_version_stays_empty() {
        assert_eq!(clean_version(""), "");
        assert_eq!(clean_version("\n\n"), "");
        assert_eq!(clean_version("  \t "), "");
    }

    #[test]
    fn only_a_working_tmux_is_healthy() {
        assert!(found("tmux 3.4", false).is_healthy());
        assert!(found("tmux 3.4", true).is_healthy());
        let missing = Findings {
            tmux: Tmux::NotFound,
            inside_session: true,
        };
        assert!(!missing.is_healthy());
        let failed = Findings {
            tmux: Tmux::Failed("x".to_owned()),
            inside_session: true,
        };
        assert!(!failed.is_healthy());
    }

    fn not_found(inside_session: bool) -> Findings {
        Findings {
            tmux: Tmux::NotFound,
            inside_session,
        }
    }

    fn failed(inside_session: bool) -> Findings {
        Findings {
            tmux: Tmux::Failed("`tmux -V` failed (exit status: 3)".to_owned()),
            inside_session,
        }
    }

    /// Rich lines without the banner.
    fn rich_body(findings: &Findings) -> Vec<String> {
        let style = rich();
        let lines = render(findings, &style);
        let banner = style.banner();
        assert!(!banner.is_empty(), "rich output starts with a banner");
        assert_eq!(lines[..banner.len()], banner[..]);
        lines[banner.len()..].to_vec()
    }

    #[test]
    fn plain_has_no_banner_and_no_next_lines() {
        let lines = render_plain(&not_found(false));
        assert_eq!(
            lines,
            [
                "tmux: not found on PATH",
                "session: not inside tmux",
                "hint: install tmux, then run `maestro doctor` again"
            ]
        );
    }

    #[test]
    fn rich_healthy_outside_a_session_suggests_starting_tmux() {
        assert_eq!(
            rich_body(&found("tmux 3.4", false)),
            [
                "+ tmux: found (tmux 3.4)",
                "- session: not inside tmux",
                "",
                "> Next: run `tmux new -s work`, then start `claude` there."
            ]
        );
    }

    #[test]
    fn rich_healthy_inside_a_session_has_no_next_line() {
        let body = rich_body(&found("tmux 3.4", true));
        assert_eq!(body, ["+ tmux: found (tmux 3.4)", "+ session: inside tmux"]);
    }

    #[test]
    fn rich_missing_tmux_keeps_prefixes_and_suggests_installing() {
        let body = rich_body(&not_found(false));
        assert_eq!(body[0], "x tmux: not found on PATH");
        assert_eq!(body[1], "- session: not inside tmux");
        assert_eq!(
            body[2],
            "> hint: install tmux, then run `maestro doctor` again"
        );
        assert!(body[3].starts_with("> Next: install tmux"), "{body:?}");
        assert_eq!(body.len(), 4);
    }

    #[test]
    fn rich_install_wording_is_only_for_a_missing_tmux() {
        for findings in [
            found("tmux 3.4", false),
            found("tmux 3.4", true),
            failed(false),
        ] {
            let body = rich_body(&findings).join("\n");
            assert!(!body.contains("install"), "{body}");
        }
    }

    #[test]
    fn rich_broken_tmux_points_at_running_tmux_directly() {
        let body = rich_body(&failed(true));
        assert!(
            body[0].starts_with("x tmux: `tmux -V` failed ("),
            "{body:?}"
        );
        assert!(
            body[2].starts_with("> hint: check that tmux works"),
            "{body:?}"
        );
        assert!(body[3].starts_with("> Next: run `tmux -V`"), "{body:?}");
    }

    #[test]
    fn rich_lines_keep_the_plain_substrings() {
        for findings in [
            found("tmux 3.4", false),
            found("tmux 3.4", true),
            not_found(false),
            failed(false),
        ] {
            let body = rich_body(&findings);
            for plain in render_plain(&findings) {
                assert!(body.iter().any(|line| line.contains(&plain)), "{plain}");
            }
        }
    }

    #[test]
    fn rich_color_paints_failures_red_and_hints_dim() {
        let style = Style {
            rich: true,
            color: true,
        };
        let banner_len = style.banner().len();

        let healthy = render(&found("tmux 3.4", false), &style);
        assert_eq!(
            &healthy[banner_len..],
            [
                "+ tmux: found (tmux 3.4)".to_owned(),
                "- session: not inside tmux".to_owned(),
                String::new(),
                style.paint(
                    Paint::Hint,
                    "> Next: run `tmux new -s work`, then start `claude` there.",
                ),
            ]
        );

        let missing = render(&not_found(true), &style);
        let body = &missing[banner_len..];
        assert_eq!(
            body[0],
            style.paint(Paint::Error, "x tmux: not found on PATH")
        );
        assert_eq!(body[1], "+ session: inside tmux");
        assert_eq!(
            body[2],
            style.paint(
                Paint::Hint,
                "> hint: install tmux, then run `maestro doctor` again"
            )
        );
        assert!(
            body[3].starts_with("\x1b[2m> Next: install tmux"),
            "{:?}",
            body[3]
        );
        assert!(body[3].ends_with("\x1b[0m"), "{:?}", body[3]);

        let broken = render(&failed(true), &style);
        let body = &broken[banner_len..];
        assert_eq!(
            body[0],
            style.paint(Paint::Error, "x tmux: `tmux -V` failed (exit status: 3)")
        );
        assert_eq!(body[1], "+ session: inside tmux");
        assert_eq!(
            body[2],
            style.paint(
                Paint::Hint,
                "> hint: check that tmux works, then run `maestro doctor` again"
            )
        );
        assert!(
            body[3].starts_with("\x1b[2m> Next: run `tmux -V`"),
            "{:?}",
            body[3]
        );
        assert!(body.iter().all(|line| line.is_ascii()), "{body:?}");
    }
}
