//! Turns raw command-line arguments into a typed `Command`.

use std::ffi::{OsStr, OsString};
use std::fmt::Display;
use std::path::PathBuf;

use crate::error::Error;
use crate::template::{self, Template, TemplateFile};

const COLOR_USAGE: &str = "[--color auto|always|never]";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Add {
        template: &'static Template,
        dir: PathBuf,
        merge: bool,
    },
    Doctor,
    Print {
        template: &'static Template,
        file: &'static TemplateFile,
    },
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

/// `args` excludes the program name. `--dir`, `--merge` and `--color` may appear anywhere.
pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Parsed, Error> {
    let mut args = args.into_iter();
    let mut positional = Vec::new();
    let mut dir = None;
    let mut color = None;
    let mut merge = false;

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
        } else if arg == "--merge" {
            if std::mem::replace(&mut merge, true) {
                return Err(usage("--merge given more than once"));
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
    let command = parse_command(positional, dir, merge)?;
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

fn parse_command(
    positional: Vec<OsString>,
    dir: Option<PathBuf>,
    merge: bool,
) -> Result<Command, Error> {
    let mut words = positional.into_iter();
    let name = words.next().ok_or_else(|| usage("missing command"))?;
    let command = match name.to_str() {
        Some("add") => Command::Add {
            template: parse_template(words.next())?,
            dir: dir.unwrap_or_else(|| PathBuf::from(".")),
            merge,
        },
        Some("doctor") => {
            reject_add_flags(&dir, merge)?;
            Command::Doctor
        }
        Some("print") => {
            reject_add_flags(&dir, merge)?;
            let template = parse_template(words.next())?;
            Command::Print {
                template,
                file: parse_file(template, words.next())?,
            }
        }
        _ => {
            return Err(usage(format_args!(
                "unknown command: {}",
                name.to_string_lossy()
            )));
        }
    };
    match words.next() {
        Some(extra) => Err(usage(format_args!(
            "unexpected argument: {}",
            extra.to_string_lossy()
        ))),
        None => Ok(command),
    }
}

fn reject_add_flags(dir: &Option<PathBuf>, merge: bool) -> Result<(), Error> {
    if dir.is_some() {
        return Err(usage("--dir is only valid with add"));
    }
    if merge {
        return Err(usage("--merge is only valid with add"));
    }
    Ok(())
}

fn parse_template(name: Option<OsString>) -> Result<&'static Template, Error> {
    let name = name.ok_or_else(|| usage("missing template name"))?;
    name.to_str()
        .and_then(template::find)
        .ok_or_else(|| usage(format_args!("unknown template: {}", name.to_string_lossy())))
}

/// The error lists the template's files, so no separate `list` command is needed.
fn parse_file(
    template: &'static Template,
    path: Option<OsString>,
) -> Result<&'static TemplateFile, Error> {
    let path = path.ok_or_else(|| usage("missing file path"))?;
    path.to_str()
        .and_then(|path| template.file(path))
        .ok_or_else(|| {
            let files: Vec<&str> = template.files().iter().map(|file| file.path).collect();
            usage(format_args!(
                "unknown file for {}: {} (files: {})",
                template.name(),
                path.to_string_lossy(),
                files.join(", ")
            ))
        })
}

/// Built from the registry so a new template appears in the help by itself.
fn usage_text() -> String {
    let names = template::ALL
        .iter()
        .map(|template| template.name())
        .collect::<Vec<_>>()
        .join("|");
    format!(
        "usage: maestro add {names} [--dir <path>] [--merge] {COLOR_USAGE}\n       maestro doctor {COLOR_USAGE}\n       maestro print {names} <file>"
    )
}

fn usage(message: impl Display) -> Error {
    Error::Usage(format!("{message}\n{}", usage_text()))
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
            template: &template::CLAUDE_TMUX,
            dir: PathBuf::from(dir),
            merge: false,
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
        assert!(message.contains(&usage_text()));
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
        assert!(usage_message(&[]).contains(&usage_text()));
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
        assert!(message.contains(&usage_text()));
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
    fn print_takes_a_template_and_one_of_its_files() {
        for file in template::CLAUDE_TMUX.files() {
            assert_eq!(
                run(&["print", "claude-tmux", file.path]).unwrap(),
                Command::Print {
                    template: &template::CLAUDE_TMUX,
                    file
                }
            );
        }
    }

    #[test]
    fn print_accepts_and_ignores_color() {
        let parsed =
            run_parsed(&["print", "claude-tmux", "CLAUDE.md", "--color", "always"]).unwrap();
        assert_eq!(parsed.color, ColorChoice::Always);
    }

    #[test]
    fn print_rejects_dir() {
        let message = usage_message(&["print", "claude-tmux", "CLAUDE.md", "--dir", "p"]);
        assert!(message.contains("--dir is only valid with add"));
    }

    #[test]
    fn print_needs_a_known_template_and_file() {
        assert!(usage_message(&["print"]).contains("missing template name"));
        assert!(usage_message(&["print", "nope"]).contains("unknown template: nope"));
        assert!(usage_message(&["print", "claude-tmux"]).contains("missing file path"));
        // The old keywords are gone, not aliased.
        assert!(usage_message(&["print", "claude-md"]).contains("unknown template: claude-md"));
    }

    #[test]
    fn an_unknown_file_lists_the_templates_files() {
        let message = usage_message(&["print", "claude-tmux", "nope.md"]);
        assert!(
            message.starts_with(
                "unknown file for claude-tmux: nope.md (files: CLAUDE.md, .claude/settings.local.json, docs/agent-teams/README.md)\n"
            ),
            "{message}"
        );
    }

    #[test]
    fn print_paths_must_match_exactly() {
        for path in [
            "claude.md",
            "./CLAUDE.md",
            "CLAUDE.md/",
            "docs",
            "",
            "/CLAUDE.md",
        ] {
            assert!(
                usage_message(&["print", "claude-tmux", path]).contains("unknown file for"),
                "{path:?}"
            );
        }
    }

    #[test]
    fn print_rejects_extra_arguments() {
        let message = usage_message(&["print", "claude-tmux", "CLAUDE.md", "more"]);
        assert!(message.contains("unexpected argument: more"));
    }

    #[test]
    fn usage_mentions_every_command() {
        let usage = usage_text();
        for word in ["maestro add", "maestro doctor", "maestro print", "usage:"] {
            assert!(usage.contains(word), "{word}");
        }
    }

    #[test]
    fn usage_is_exactly_the_documented_text() {
        assert_eq!(
            usage_text(),
            "usage: maestro add claude-tmux [--dir <path>] [--merge] [--color auto|always|never]\n       maestro doctor [--color auto|always|never]\n       maestro print claude-tmux <file>"
        );
    }

    #[test]
    fn usage_lists_every_registered_template() {
        for template in template::ALL {
            assert!(usage_text().contains(template.name()));
            let parsed = run(&["add", template.name()]).unwrap();
            assert!(matches!(parsed, Command::Add { template: t, .. } if t == *template));
        }
    }

    #[test]
    fn merge_flag_parses_anywhere_for_add() {
        for args in [
            ["add", "claude-tmux", "--merge"].as_slice(),
            &["--merge", "add", "claude-tmux"],
            &["add", "--merge", "claude-tmux"],
        ] {
            assert_eq!(
                run(args).unwrap(),
                Command::Add {
                    template: &template::CLAUDE_TMUX,
                    dir: PathBuf::from("."),
                    merge: true
                }
            );
        }
        assert!(matches!(
            run(&["add", "claude-tmux", "--dir", "x", "--merge"]),
            Ok(Command::Add { merge: true, .. })
        ));
    }

    #[test]
    fn merge_is_off_by_default() {
        assert!(matches!(
            run(&["add", "claude-tmux"]),
            Ok(Command::Add { merge: false, .. })
        ));
    }

    #[test]
    fn merge_is_only_valid_with_add() {
        for args in [
            ["doctor", "--merge"].as_slice(),
            &["print", "claude-tmux", "CLAUDE.md", "--merge"],
            &["--merge", "print", "claude-tmux", "CLAUDE.md"],
        ] {
            assert!(
                usage_message(args).starts_with("--merge is only valid with add"),
                "{args:?}"
            );
        }
    }

    #[test]
    fn repeated_merge_is_an_error() {
        assert!(
            usage_message(&["add", "claude-tmux", "--merge", "--merge"])
                .starts_with("--merge given more than once")
        );
    }

    #[test]
    fn merge_lookalikes_are_rejected() {
        for bad in ["--merge=1", "--MERGE", "--merg", "-merge"] {
            assert!(
                usage_message(&["add", "claude-tmux", bad]).starts_with("unknown flag"),
                "{bad}"
            );
        }
        // A flag's value is never a flag.
        assert!(run(&["add", "claude-tmux", "--color", "--merge"]).is_err());
        assert!(run(&["add", "claude-tmux", "--merge", "--dir"]).is_err());
    }

    #[test]
    fn merge_as_dir_value_is_a_directory_name() {
        let Command::Add { dir, merge, .. } =
            run(&["add", "claude-tmux", "--dir", "--merge"]).unwrap()
        else {
            panic!("expected add");
        };
        assert_eq!(dir, PathBuf::from("--merge"));
        assert!(!merge);
    }

    #[test]
    fn usage_mentions_merge() {
        assert!(usage_message(&[]).contains("[--merge]"));
    }
}
