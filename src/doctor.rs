//! `maestro doctor`: checks that this machine can run the claude-tmux setup.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::process::Command;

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

/// Lines to print, without trailing newlines.
pub fn render(findings: &Findings) -> Vec<String> {
    let mut lines = Vec::new();
    match &findings.tmux {
        Tmux::Found { version } if version.is_empty() => lines.push("tmux: found".to_owned()),
        Tmux::Found { version } => lines.push(format!("tmux: found ({version})")),
        Tmux::NotFound => lines.push("tmux: not found on PATH".to_owned()),
        Tmux::Failed(reason) => lines.push(format!("tmux: {reason}")),
    }
    lines.push(if findings.inside_session {
        "session: inside tmux".to_owned()
    } else {
        "session: not inside tmux".to_owned()
    });
    match findings.tmux {
        Tmux::Found { .. } => {}
        Tmux::NotFound => {
            lines.push("hint: install tmux, then run `maestro doctor` again".to_owned());
        }
        Tmux::Failed(_) => {
            lines.push("hint: check that tmux works, then run `maestro doctor` again".to_owned());
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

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
            render(&found("tmux 3.4", false)),
            ["tmux: found (tmux 3.4)", "session: not inside tmux"]
        );
    }

    #[test]
    fn tmux_found_inside_a_session() {
        assert_eq!(
            render(&found("tmux 3.4", true)),
            ["tmux: found (tmux 3.4)", "session: inside tmux"]
        );
    }

    #[test]
    fn tmux_found_without_a_version() {
        assert_eq!(render(&found("", false))[0], "tmux: found");
    }

    #[test]
    fn tmux_missing_is_reported_with_a_hint() {
        let findings = Findings {
            tmux: Tmux::NotFound,
            inside_session: false,
        };
        let lines = render(&findings);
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
            render(&findings)[0],
            "tmux: cannot run tmux: permission denied"
        );
    }

    #[test]
    fn broken_tmux_does_not_get_an_install_hint() {
        let findings = Findings {
            tmux: Tmux::Failed("cannot run tmux: permission denied".to_owned()),
            inside_session: false,
        };
        let lines = render(&findings);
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
}
