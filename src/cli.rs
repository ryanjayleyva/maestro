//! Turns raw command-line arguments into a typed `Command`.

use std::ffi::{OsStr, OsString};
use std::fmt::Display;
use std::path::PathBuf;

use crate::error::Error;

const USAGE: &str = "usage: maestro add claude-tmux [--dir <path>] [--color auto|always|never]\n       maestro doctor [--color auto|always|never]\n       maestro print claude-md|settings";

#[derive(Debug, PartialEq, Eq)]
pub enum Template {
    ClaudeTmux,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PrintTarget {
    ClaudeMd,
    Settings,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Add { template: Template, dir: PathBuf },
    Doctor,
    Print { target: PrintTarget },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorChoice {
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    pub command: Command,
    pub color: ColorChoice,
}

/// `args` excludes the program name. `--dir` and `--color` may appear anywhere.
pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Parsed, Error> {
    let mut args = args.into_iter();
    let mut positional = Vec::new();
    let mut dir = None;
    let mut color = None;

    while let Some(arg) = args.next() {
        if arg == "--dir" {
            let value = args.next().ok_or_else(|| usage("--dir needs a value"))?;
            if value.is_empty() {
                return Err(usage("--dir must not be empty"));
            }
            if dir.replace(PathBuf::from(value)).is_some() {
                return Err(usage("--dir given more than once"));
            }
        } else if arg == "--color" {
            let value = args.next().ok_or_else(|| usage("--color needs a value"))?;
            if color.replace(parse_color(&value)?).is_some() {
                return Err(usage("--color given more than once"));
            }
        } else if arg.to_str().is_some_and(|s| s.starts_with('-')) {
            return Err(usage(format_args!(
                "unknown flag: {}",
                arg.to_string_lossy()
            )));
        } else {
            positional.push(arg);
        }
    }

    let color = color.unwrap_or_default();
    let command = parse_command(positional, dir)?;
    Ok(Parsed { command, color })
}

fn parse_color(value: &OsStr) -> Result<ColorChoice, Error> {
    match value.to_str() {
        Some("auto") => Ok(ColorChoice::Auto),
        Some("always") => Ok(ColorChoice::Always),
        Some("never") => Ok(ColorChoice::Never),
        _ => Err(usage(format_args!(
            "--color must be auto, always or never, not: {}",
            value.to_string_lossy()
        ))),
    }
}

fn parse_command(positional: Vec<OsString>, dir: Option<PathBuf>) -> Result<Command, Error> {
    let mut positional = positional.into_iter();
    let command = positional.next().ok_or_else(|| usage("missing command"))?;
    if command == "doctor" || command == "print" {
        if dir.is_some() {
            return Err(usage("--dir is only valid with add"));
        }
        if command == "doctor" {
            return match positional.next() {
                Some(extra) => Err(unexpected(&extra)),
                None => Ok(Command::Doctor),
            };
        }
        let target = positional
            .next()
            .ok_or_else(|| usage("missing print target"))?;
        let target = if target == "claude-md" {
            PrintTarget::ClaudeMd
        } else if target == "settings" {
            PrintTarget::Settings
        } else {
            return Err(usage(format_args!(
                "unknown print target: {}",
                target.to_string_lossy()
            )));
        };
        return match positional.next() {
            Some(extra) => Err(unexpected(&extra)),
            None => Ok(Command::Print { target }),
        };
    }
    if command != "add" {
        return Err(usage(format_args!(
            "unknown command: {}",
            command.to_string_lossy()
        )));
    }
    let name = positional
        .next()
        .ok_or_else(|| usage("missing template name"))?;
    let template = if name == "claude-tmux" {
        Template::ClaudeTmux
    } else {
        return Err(usage(format_args!(
            "unknown template: {}",
            name.to_string_lossy()
        )));
    };
    if let Some(extra) = positional.next() {
        return Err(unexpected(&extra));
    }

    Ok(Command::Add {
        template,
        dir: dir.unwrap_or_else(|| PathBuf::from(".")),
    })
}

fn unexpected(arg: &OsStr) -> Error {
    usage(format_args!(
        "unexpected argument: {}",
        arg.to_string_lossy()
    ))
}

fn usage(message: impl Display) -> Error {
    Error::Usage(format!("{message}\n{USAGE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_parsed(args: &[&str]) -> Result<Parsed, Error> {
        parse(args.iter().map(OsString::from))
    }

    fn run(args: &[&str]) -> Result<Command, Error> {
        run_parsed(args).map(|parsed| parsed.command)
    }

    fn usage_message(args: &[&str]) -> String {
        match run(args) {
            Err(Error::Usage(message)) => message,
            other => panic!("expected a usage error, got {other:?}"),
        }
    }

    fn add(dir: &str) -> Command {
        Command::Add {
            template: Template::ClaudeTmux,
            dir: PathBuf::from(dir),
        }
    }

    #[test]
    fn dir_defaults_to_current_directory() {
        assert_eq!(run(&["add", "claude-tmux"]).unwrap(), add("."));
    }

    #[test]
    fn dir_after_template() {
        let parsed = run(&["add", "claude-tmux", "--dir", "proj"]).unwrap();
        assert_eq!(parsed, add("proj"));
    }

    #[test]
    fn dir_before_template() {
        let parsed = run(&["add", "--dir", "proj", "claude-tmux"]).unwrap();
        assert_eq!(parsed, add("proj"));
    }

    #[test]
    fn doctor_takes_no_arguments() {
        assert_eq!(run(&["doctor"]).unwrap(), Command::Doctor);
    }

    #[test]
    fn doctor_rejects_extra_arguments() {
        let message = usage_message(&["doctor", "claude-tmux"]);
        assert!(message.contains("unexpected argument: claude-tmux"));
    }

    #[test]
    fn doctor_rejects_dir() {
        let message = usage_message(&["doctor", "--dir", "proj"]);
        assert!(message.contains("--dir is only valid with add"));
    }

    #[test]
    fn empty_args() {
        assert!(usage_message(&[]).contains("missing command"));
    }

    #[test]
    fn unknown_command() {
        assert!(usage_message(&["remove", "claude-tmux"]).contains("unknown command: remove"));
    }

    #[test]
    fn flag_first_still_needs_a_command() {
        assert!(usage_message(&["--dir", "x"]).contains("missing command"));
    }

    #[test]
    fn dir_equals_form_is_an_unknown_flag() {
        let message = usage_message(&["add", "claude-tmux", "--dir=proj"]);
        assert!(message.contains("unknown flag: --dir=proj"));
    }

    #[test]
    fn missing_template() {
        assert!(usage_message(&["add"]).contains("missing template"));
    }

    #[test]
    fn unknown_template() {
        assert!(usage_message(&["add", "nope"]).contains("unknown template: nope"));
    }

    #[test]
    fn missing_dir_value() {
        assert!(usage_message(&["add", "claude-tmux", "--dir"]).contains("--dir needs a value"));
    }

    #[test]
    fn empty_dir_value() {
        let message = usage_message(&["add", "claude-tmux", "--dir", ""]);
        assert!(message.contains("--dir must not be empty"));
        assert!(message.contains(USAGE));
    }

    #[test]
    fn repeated_dir() {
        let message = usage_message(&["add", "claude-tmux", "--dir", "a", "--dir", "b"]);
        assert!(message.contains("more than once"));
    }

    #[test]
    fn unknown_flag() {
        assert!(
            usage_message(&["add", "claude-tmux", "--force"]).contains("unknown flag: --force")
        );
    }

    #[test]
    fn extra_positional() {
        let message = usage_message(&["add", "claude-tmux", "extra"]);
        assert!(message.contains("unexpected argument: extra"));
    }

    #[test]
    fn dir_value_may_start_with_a_dash() {
        let parsed = run(&["add", "claude-tmux", "--dir", "-odd"]).unwrap();
        assert_eq!(parsed, add("-odd"));
    }

    #[test]
    fn errors_include_usage_hint() {
        assert!(usage_message(&[]).contains(USAGE));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_dir_is_preserved() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        let raw = OsString::from_vec(vec![b'd', 0xff, b'r']);
        let args = [
            OsString::from("add"),
            OsString::from("claude-tmux"),
            OsString::from("--dir"),
            raw.clone(),
        ];
        let Command::Add { dir, .. } = parse(args).unwrap().command else {
            panic!("expected an add command");
        };
        assert_eq!(dir.as_os_str().as_bytes(), raw.as_bytes());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_unknown_command_is_reported() {
        use std::os::unix::ffi::OsStringExt;

        let result = parse([OsString::from_vec(vec![0xff])]);
        assert!(matches!(result, Err(Error::Usage(m)) if m.contains("unknown command")));
    }

    fn color(args: &[&str]) -> ColorChoice {
        run_parsed(args).unwrap().color
    }

    #[test]
    fn color_defaults_to_auto() {
        assert_eq!(color(&["doctor"]), ColorChoice::Auto);
    }

    #[test]
    fn color_values_parse_for_add_and_doctor() {
        assert_eq!(color(&["doctor", "--color", "always"]), ColorChoice::Always);
        assert_eq!(
            color(&["add", "claude-tmux", "--color", "never"]),
            ColorChoice::Never
        );
        assert_eq!(color(&["doctor", "--color", "auto"]), ColorChoice::Auto);
    }

    #[test]
    fn color_may_appear_anywhere() {
        let parsed = run_parsed(&["--color", "never", "add", "--dir", "p", "claude-tmux"]).unwrap();
        assert_eq!(parsed.color, ColorChoice::Never);
        assert_eq!(parsed.command, add("p"));
    }

    #[test]
    fn color_missing_value() {
        assert!(usage_message(&["doctor", "--color"]).contains("--color needs a value"));
    }

    #[test]
    fn color_invalid_value() {
        let message = usage_message(&["doctor", "--color", "rainbow"]);
        assert!(message.contains("auto, always or never, not: rainbow"));
        assert!(message.contains(USAGE));
    }

    #[test]
    fn color_repeated_even_with_the_same_value() {
        let message = usage_message(&["doctor", "--color", "never", "--color", "never"]);
        assert!(message.contains("--color given more than once"));
    }

    #[test]
    fn color_equals_form_is_an_unknown_flag() {
        assert!(usage_message(&["doctor", "--color=never"]).contains("unknown flag"));
    }

    #[test]
    fn print_targets() {
        assert_eq!(
            run(&["print", "claude-md"]).unwrap(),
            Command::Print {
                target: PrintTarget::ClaudeMd
            }
        );
        assert_eq!(
            run(&["print", "settings"]).unwrap(),
            Command::Print {
                target: PrintTarget::Settings
            }
        );
    }

    #[test]
    fn print_accepts_and_ignores_color() {
        let parsed = run_parsed(&["print", "settings", "--color", "always"]).unwrap();
        assert_eq!(parsed.color, ColorChoice::Always);
    }

    #[test]
    fn print_rejects_dir() {
        let message = usage_message(&["print", "settings", "--dir", "p"]);
        assert!(message.contains("--dir is only valid with add"));
    }

    #[test]
    fn print_needs_a_known_target() {
        assert!(usage_message(&["print"]).contains("missing print target"));
        assert!(usage_message(&["print", "nope"]).contains("unknown print target: nope"));
    }

    #[test]
    fn print_rejects_extra_arguments() {
        let message = usage_message(&["print", "settings", "more"]);
        assert!(message.contains("unexpected argument: more"));
    }

    #[test]
    fn usage_mentions_every_command() {
        for word in ["maestro add", "maestro doctor", "maestro print", "usage:"] {
            assert!(USAGE.contains(word), "{word}");
        }
    }
}
