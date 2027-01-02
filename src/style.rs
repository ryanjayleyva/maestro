//! How output is decorated. Pure: callers pass in what they detected, and this
//! module never reads the environment or a terminal.
//!
//! Decoration is deliberately small: ASCII glyphs and layout for humans, and
//! color (ANSI SGR) on the banner only. Messages themselves are never colored.

use crate::cli::ColorChoice;

/// Rich output is for a human at a terminal; plain output is the stable,
/// script-readable form. `color` is only ever true when `rich` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub rich: bool,
    pub color: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum Glyph {
    Added,
    Skipped,
    Failed,
    Warn,
    Ok,
    Next,
}

const BANNER: [&str; 4] = [
    r" _ __ ___   __ _  ___  ___| |_ _ __ ___",
    r"| '_ ` _ \ / _` |/ _ \/ __| __| '__/ _ \",
    r"| | | | | | (_| |  __/\__ \ |_| | | (_) |",
    r"|_| |_| |_|\__,_|\___||___/\__|_|  \___/",
];

const BANNER_START: &str = "\x1b[1;36m";
const BANNER_END: &str = "\x1b[0m";

impl Style {
    /// No decoration at all: today's stable output.
    pub fn plain() -> Style {
        Style {
            rich: false,
            color: false,
        }
    }

    /// `no_color` means NO_COLOR is set and non-empty; `no_ansi` means the
    /// terminal cannot render escape codes. Both only remove color: a terminal
    /// still gets the rich layout.
    pub fn detect(choice: ColorChoice, is_tty: bool, no_color: bool, no_ansi: bool) -> Style {
        match choice {
            ColorChoice::Never => Style::plain(),
            ColorChoice::Always => Style {
                rich: true,
                color: true,
            },
            ColorChoice::Auto => Style {
                rich: is_tty,
                color: is_tty && !no_color && !no_ansi,
            },
        }
    }

    pub fn glyph(&self, glyph: Glyph) -> &'static str {
        match glyph {
            Glyph::Added | Glyph::Ok => "+",
            Glyph::Skipped => "-",
            Glyph::Failed => "x",
            Glyph::Warn => "!",
            Glyph::Next => ">",
        }
    }

    /// The banner lines followed by one blank line; empty unless rich.
    pub fn banner(&self) -> Vec<String> {
        if !self.rich {
            return Vec::new();
        }
        let mut lines: Vec<String> = BANNER
            .iter()
            .map(|line| {
                if self.color {
                    format!("{BANNER_START}{line}{BANNER_END}")
                } else {
                    (*line).to_owned()
                }
            })
            .collect();
        lines.push(String::new());
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RICH_NO_COLOR: Style = Style {
        rich: true,
        color: false,
    };
    const RICH_COLOR: Style = Style {
        rich: true,
        color: true,
    };

    #[test]
    fn detect_table() {
        use ColorChoice::{Always, Auto, Never};
        // (choice, is_tty, no_color, no_ansi, expected)
        let cases = [
            (Auto, false, false, false, Style::plain()),
            (Auto, true, false, false, RICH_COLOR),
            (Auto, true, true, false, RICH_NO_COLOR),
            (Auto, true, false, true, RICH_NO_COLOR),
            (Auto, true, true, true, RICH_NO_COLOR),
            (Auto, false, true, true, Style::plain()),
            (Always, false, false, false, RICH_COLOR),
            (Always, true, true, true, RICH_COLOR),
            (Never, true, false, false, Style::plain()),
            (Never, false, false, false, Style::plain()),
        ];
        for (choice, tty, no_color, no_ansi, expected) in cases {
            assert_eq!(
                Style::detect(choice, tty, no_color, no_ansi),
                expected,
                "{choice:?} tty={tty} no_color={no_color} no_ansi={no_ansi}"
            );
        }
    }

    #[test]
    fn glyphs_are_ascii() {
        let all = [
            Glyph::Added,
            Glyph::Skipped,
            Glyph::Failed,
            Glyph::Ok,
            Glyph::Next,
        ];
        for glyph in all {
            let text = RICH_NO_COLOR.glyph(glyph);
            assert!(text.is_ascii() && text.len() == 1);
        }
    }

    #[test]
    fn banner_is_empty_when_plain() {
        assert!(Style::plain().banner().is_empty());
    }

    #[test]
    fn banner_is_ascii_small_and_ends_with_a_blank_line() {
        for style in [RICH_NO_COLOR, RICH_COLOR] {
            let lines = style.banner();
            assert!(lines.len() <= 6, "{} lines", lines.len());
            assert_eq!(lines.last().map(String::as_str), Some(""));
            assert!(lines.iter().all(|line| line.is_ascii()));
        }
    }

    #[test]
    fn banner_art_fits_in_72_columns() {
        for line in RICH_NO_COLOR.banner() {
            assert!(line.len() <= 72, "too wide: {line:?}");
        }
    }

    #[test]
    fn banner_has_escape_codes_only_with_color() {
        let uncolored = RICH_NO_COLOR.banner();
        assert!(uncolored.iter().all(|line| !line.contains('\x1b')));

        let colored = RICH_COLOR.banner();
        let (blank, art) = colored.split_last().unwrap();
        assert!(blank.is_empty());
        for line in art {
            assert!(line.starts_with(BANNER_START) && line.ends_with(BANNER_END));
        }
    }

    #[test]
    fn colored_banner_has_the_same_art_as_uncolored() {
        let strip = |line: &String| line.replace(BANNER_START, "").replace(BANNER_END, "");
        let colored: Vec<String> = RICH_COLOR.banner().iter().map(strip).collect();
        assert_eq!(colored, RICH_NO_COLOR.banner());
    }
}
