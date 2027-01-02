//! Pure decisions about files that already exist in a project: does this
//! `CLAUDE.md` or `settings.local.json` look configured, and what would
//! merging the template into it produce?
//!
//! Nothing here touches the file system. The caller (`install`) reads a file
//! within its safety limits and hands the text over; this module never sees a
//! path and never returns file content, only a verdict, text to add, or key
//! paths taken from the template.
//!
//! What counts as configured is derived from the template files themselves, so
//! a change to the template changes what is expected here.

use crate::template;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fmt;

/// Whether an existing file looks like it already has the template's setup.
/// `Unknown` means the file could not be judged; callers treat it as `Missing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detection {
    Present,
    Missing,
    Unknown,
}

/// Why a settings file or a `CLAUDE.md` is not changed automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// Not valid JSON: comments, trailing commas, a byte-order mark, ...
    Unparseable,
    NotObject,
    /// Rewriting would silently drop all but the last of the repeated keys.
    DuplicateKeys,
    /// Rewriting would print a number differently (`1E2`, `0.10`, huge integers).
    NumberFormatting,
    /// The result would not be recognized as configured on the next run.
    Unstable,
}

impl Unsupported {
    pub fn as_str(self) -> &'static str {
        match self {
            Unsupported::Unparseable => {
                "not valid JSON (comments, trailing commas, or a byte-order mark)"
            }
            Unsupported::NotObject => "top level is not an object",
            Unsupported::DuplicateKeys => "duplicate keys",
            Unsupported::NumberFormatting => "contains numbers that rewriting would reformat",
            Unsupported::Unstable => "cannot be changed safely",
        }
    }
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    /// The complete new file text: pretty-printed JSON and a trailing newline.
    Merged(String),
    /// Every template key is already there with the template's value.
    Unchanged,
    /// Dotted key paths, taken from the template, whose existing value differs.
    /// Never the values, which may be secrets.
    Conflict(Vec<String>),
    Unsupported(Unsupported),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Append {
    AlreadyPresent,
    /// Only the bytes to add after the existing content.
    Suffix(String),
    Unsupported(Unsupported),
}

// ---------------------------------------------------------------- CLAUDE.md

/// Present when a line outside code fences and HTML comments is exactly the
/// template's section heading (trailing whitespace and a leading byte-order
/// mark aside). Never `Unknown`: any text can be judged.
pub fn detect_claude_md(text: &str) -> Detection {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let heading = template::claude_md_heading();
    let mut fence: Option<(char, usize)> = None;
    let mut in_comment = false;

    for line in text.split('\n') {
        if let Some((mark, length)) = fence {
            if closes_fence(line, mark, length) {
                fence = None;
            }
            continue;
        }
        if in_comment {
            if line.contains("-->") {
                in_comment = false;
            }
            continue;
        }
        if let Some(opened) = opens_fence(line) {
            fence = Some(opened);
            continue;
        }
        if line.trim_end() == heading {
            return Detection::Present;
        }
        if let Some(at) = line.find("<!--")
            && !line[at + 4..].contains("-->")
        {
            in_comment = true;
        }
    }
    Detection::Missing
}

/// CommonMark: up to three spaces, then three or more backticks or tildes.
/// A backtick fence's info string may not contain a backtick.
fn opens_fence(line: &str) -> Option<(char, usize)> {
    let (mark, length, rest) = fence_run(line)?;
    if length < 3 || (mark == '`' && rest.contains('`')) {
        return None;
    }
    Some((mark, length))
}

fn closes_fence(line: &str, mark: char, opened_length: usize) -> bool {
    match fence_run(line) {
        Some((found, length, rest)) => {
            found == mark && length >= opened_length && rest.trim().is_empty()
        }
        None => false,
    }
}

/// The leading run of fence characters after at most three spaces of indent.
fn fence_run(line: &str) -> Option<(char, usize, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let body = &line[indent..];
    let mark = body.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = body.chars().take_while(|&c| c == mark).count();
    Some((mark, length, &body[length..]))
}

/// The bytes to add after `existing` so the section is present. Existing bytes
/// are never touched: this only ever extends the file.
pub fn append_suffix(existing: &str) -> Append {
    if detect_claude_md(existing) == Detection::Present {
        return Append::AlreadyPresent;
    }
    let mut suffix = format!("{}{}\n", separator(existing), template::claude_md_section());
    if uses_crlf(existing) {
        suffix = suffix.replace('\n', "\r\n");
    }
    let mut result = String::with_capacity(existing.len() + suffix.len());
    result.push_str(existing);
    result.push_str(&suffix);
    // An unclosed code fence, say, would swallow the section and make every
    // run append it again.
    if detect_claude_md(&result) == Detection::Present {
        Append::Suffix(suffix)
    } else {
        Append::Unsupported(Unsupported::Unstable)
    }
}

/// CRLF only when every line ends that way; a mixed file gets LF.
fn uses_crlf(text: &str) -> bool {
    let crlf = text.matches("\r\n").count();
    crlf > 0 && crlf == text.matches('\n').count()
}

/// Whatever is needed to leave exactly one blank line before the section.
/// A final lone `\r` is not a line ending.
fn separator(existing: &str) -> &'static str {
    let Some(without_last) = existing.strip_suffix('\n') else {
        return if existing.is_empty() { "" } else { "\n\n" };
    };
    let previous = without_last.strip_suffix('\r').unwrap_or(without_last);
    if previous.is_empty() || previous.ends_with('\n') {
        ""
    } else {
        "\n"
    }
}

// ------------------------------------------------------ settings.local.json

/// `Present` only when merging would change nothing.
pub fn detect_settings(text: &str) -> Detection {
    match merge_settings(text) {
        MergeOutcome::Unchanged => Detection::Present,
        MergeOutcome::Merged(_)
        | MergeOutcome::Conflict(_)
        | MergeOutcome::Unsupported(Unsupported::NumberFormatting | Unsupported::Unstable) => {
            Detection::Missing
        }
        MergeOutcome::Unsupported(
            Unsupported::Unparseable | Unsupported::NotObject | Unsupported::DuplicateKeys,
        ) => Detection::Unknown,
    }
}

/// Adds the template's keys that are missing, recursively, keeping every
/// existing key and its order. Refuses (`Unsupported`) whenever re-serializing
/// could lose or change anything but whitespace and string escapes.
pub fn merge_settings(existing: &str) -> MergeOutcome {
    let Some(Value::Object(wanted)) = serde_json::from_str(template::settings_json()).ok() else {
        return MergeOutcome::Unsupported(Unsupported::Unstable);
    };

    let (mut merged, original_numbers) = if is_blank(existing) {
        (Map::new(), Vec::new())
    } else {
        let map = match serde_json::from_str::<Value>(existing) {
            Ok(Value::Object(map)) => map,
            Ok(_) => return MergeOutcome::Unsupported(Unsupported::NotObject),
            Err(_) => return MergeOutcome::Unsupported(Unsupported::Unparseable),
        };
        let scan = scan(existing);
        // serde_json keeps the last of repeated keys; the lexer counts every one.
        if scan.duplicate || scan.keys != count_keys(&map) {
            return MergeOutcome::Unsupported(Unsupported::DuplicateKeys);
        }
        (map, scan.numbers)
    };

    let mut conflicts = Vec::new();
    let mut inserted = false;
    merge_into(&wanted, &mut merged, "", &mut conflicts, &mut inserted);
    if !conflicts.is_empty() {
        return MergeOutcome::Conflict(conflicts);
    }
    if !inserted {
        return MergeOutcome::Unchanged;
    }

    let Ok(mut text) = serde_json::to_string_pretty(&Value::Object(merged)) else {
        return MergeOutcome::Unsupported(Unsupported::Unstable);
    };
    text.push('\n');

    if scan(&text).numbers != original_numbers {
        return MergeOutcome::Unsupported(Unsupported::NumberFormatting);
    }
    // What we would write must read back as fully configured.
    if merge_settings(&text) != MergeOutcome::Unchanged {
        return MergeOutcome::Unsupported(Unsupported::Unstable);
    }
    MergeOutcome::Merged(text)
}

fn is_blank(text: &str) -> bool {
    text.trim_matches([' ', '\t', '\n', '\r']).is_empty()
}

fn merge_into(
    wanted: &Map<String, Value>,
    existing: &mut Map<String, Value>,
    path: &str,
    conflicts: &mut Vec<String>,
    inserted: &mut bool,
) {
    for (key, value) in wanted {
        let here = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        match existing.get_mut(key) {
            None => {
                existing.insert(key.clone(), value.clone());
                *inserted = true;
            }
            Some(Value::Object(inner)) if value.is_object() => {
                if let Value::Object(wanted_inner) = value {
                    merge_into(wanted_inner, inner, &here, conflicts, inserted);
                }
            }
            Some(current) if current == value => {}
            Some(_) => conflicts.push(here),
        }
    }
}

fn count_keys(map: &Map<String, Value>) -> usize {
    map.values().map(count_value_keys).sum::<usize>() + map.len()
}

fn count_value_keys(value: &Value) -> usize {
    match value {
        Value::Object(map) => count_keys(map),
        Value::Array(items) => items.iter().map(count_value_keys).sum(),
        _ => 0,
    }
}

#[derive(Default)]
struct Scan<'a> {
    /// Every number exactly as written, in document order.
    numbers: Vec<&'a str>,
    /// Object keys seen, counting repeats.
    keys: usize,
    /// The same key, spelled identically, twice in one object.
    duplicate: bool,
}

enum Frame<'a> {
    Object {
        keys: HashSet<&'a str>,
        expect_key: bool,
    },
    Array,
}

/// A small lexer for text serde_json already accepted as valid JSON; it is
/// iterative, so nesting cannot overflow the stack.
fn scan(text: &str) -> Scan<'_> {
    let bytes = text.as_bytes();
    let mut found = Scan::default();
    let mut stack: Vec<Frame<'_>> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let mut end = i + 1;
                while end < bytes.len() && bytes[end] != b'"' {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                if let Some(Frame::Object { keys, expect_key }) = stack.last_mut()
                    && *expect_key
                {
                    found.keys += 1;
                    if let Some(lexeme) = text.get(i..=end)
                        && !keys.insert(lexeme)
                    {
                        found.duplicate = true;
                    }
                    *expect_key = false;
                }
                i = end;
            }
            b'{' => stack.push(Frame::Object {
                keys: HashSet::new(),
                expect_key: true,
            }),
            b'[' => stack.push(Frame::Array),
            b'}' | b']' => {
                stack.pop();
            }
            b',' => {
                if let Some(Frame::Object { expect_key, .. }) = stack.last_mut() {
                    *expect_key = true;
                }
            }
            b'-' | b'0'..=b'9' => {
                let mut end = i;
                while end < bytes.len()
                    && matches!(bytes[end], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                {
                    end += 1;
                }
                if let Some(lexeme) = text.get(i..end) {
                    found.numbers.push(lexeme);
                }
                i = end - 1;
            }
            _ => {}
        }
        i += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heading() -> &'static str {
        template::claude_md_heading()
    }

    fn section() -> &'static str {
        template::claude_md_section()
    }

    fn suffix(existing: &str) -> String {
        match append_suffix(existing) {
            Append::Suffix(text) => text,
            other => panic!("expected a suffix, got {other:?}"),
        }
    }

    // ---- CLAUDE.md detection

    #[test]
    fn heading_must_be_a_whole_line() {
        let h = heading();
        let present = [
            h.to_string(),
            format!("{h}\n"),
            format!("{h}   \r\n"),
            format!("{h}\t\n"),
            format!("intro\n\n{h}\nbody"),
            format!("\u{feff}{h}"),
            format!("{}\n{h}", "a".repeat(3)),
        ];
        for text in present {
            assert_eq!(detect_claude_md(&text), Detection::Present, "{text:?}");
        }
        let missing = [
            String::new(),
            "# Title\n".to_string(),
            format!(" {h}"),
            format!("\t{h}"),
            format!("{h} extra"),
            format!("x{h}"),
            format!("> {h}"),
            format!("- {h}"),
            format!("#{h}"),
        ];
        for text in missing {
            assert_eq!(detect_claude_md(&text), Detection::Missing, "{text:?}");
        }
    }

    #[test]
    fn heading_inside_code_fences_does_not_count() {
        let h = heading();
        for text in [
            format!("```\n{h}\n```\n"),
            format!("~~~\n{h}\n~~~\n"),
            format!("````\n{h}\n```\n{h}\n````\n"),
            format!("  ```md\n{h}\n  ```\n"),
            format!("```\n{h}\n"),
        ] {
            assert_eq!(detect_claude_md(&text), Detection::Missing, "{text:?}");
        }
    }

    #[test]
    fn heading_after_a_closed_fence_counts() {
        let h = heading();
        for text in [
            format!("```\ncode\n```\n{h}\n"),
            format!("~~~\ncode\n~~~~\n{h}\n"),
            // A tilde does not close a backtick fence, but the next backtick line does.
            format!("```\n~~~\n```\n{h}\n"),
            // Four spaces of indent is code, not a fence.
            format!("    ```\n{h}\n"),
            // A backtick fence's info string may not hold a backtick.
            format!("``` `x`\n{h}\n"),
        ] {
            assert_eq!(detect_claude_md(&text), Detection::Present, "{text:?}");
        }
    }

    #[test]
    fn heading_inside_html_comments_does_not_count() {
        let h = heading();
        assert_eq!(
            detect_claude_md(&format!("<!--\n{h}\n-->\n")),
            Detection::Missing
        );
        assert_eq!(
            detect_claude_md(&format!("<!-- note -->\n{h}\n")),
            Detection::Present
        );
        assert_eq!(
            detect_claude_md(&format!("<!-- open\n{h}\n")),
            Detection::Missing
        );
    }

    // ---- append_suffix

    #[test]
    fn suffix_separates_by_the_file_ending() {
        let s = format!("{}\n", section());
        assert_eq!(suffix(""), s);
        assert_eq!(suffix("x"), format!("\n\n{s}"));
        assert_eq!(suffix("x\n"), format!("\n{s}"));
        assert_eq!(suffix("x\n\n"), s);
        assert_eq!(suffix("\n"), s);
        assert_eq!(suffix("   "), format!("\n\n{s}"));
        assert_eq!(suffix("x\r"), format!("\n\n{s}"));
    }

    #[test]
    fn crlf_files_get_crlf_and_mixed_files_get_lf() {
        let crlf = format!("{}\n", section()).replace('\n', "\r\n");
        assert_eq!(suffix("x\r\n"), format!("\r\n{crlf}"));
        assert_eq!(suffix("x\r\n\r\n"), crlf);
        assert_eq!(suffix("x\r\ny"), format!("\r\n\r\n{crlf}"));
        let lf = format!("{}\n", section());
        assert_eq!(suffix("x\r\ny\n"), format!("\n{lf}"));
        assert!(!suffix("x\n").contains('\r'));
    }

    #[test]
    fn appended_text_is_detected_and_a_second_append_does_nothing() {
        let h = heading();
        let inputs = [
            "",
            "x",
            "x\n",
            "x\n\n",
            "x\r\n",
            "x\r\ny",
            "x\r\ny\n",
            "\u{feff}",
            "\u{feff}# T\n",
            "   ",
            "\r",
            "\n",
            "<!-- c -->\n",
            "```\ncode\n```\n",
        ];
        for existing in inputs {
            let added = suffix(existing);
            let result = format!("{existing}{added}");
            assert!(result.starts_with(existing), "{existing:?}");
            assert_eq!(
                detect_claude_md(&result),
                Detection::Present,
                "{existing:?}"
            );
            assert_eq!(
                append_suffix(&result),
                Append::AlreadyPresent,
                "{existing:?}"
            );
            assert!(result.contains(h));
        }
    }

    #[test]
    fn present_heading_means_nothing_is_appended() {
        let text = format!("{}\n", heading());
        assert_eq!(append_suffix(&text), Append::AlreadyPresent);
    }

    #[test]
    fn an_unclosed_fence_is_refused_not_appended_forever() {
        for existing in ["```\ncode\n", "~~~\n", "<!-- open\n"] {
            assert_eq!(
                append_suffix(existing),
                Append::Unsupported(Unsupported::Unstable),
                "{existing:?}"
            );
        }
    }

    // ---- settings

    fn merged(existing: &str) -> String {
        match merge_settings(existing) {
            MergeOutcome::Merged(text) => text,
            other => panic!("expected Merged for {existing:?}, got {other:?}"),
        }
    }

    fn unsupported(existing: &str) -> Unsupported {
        match merge_settings(existing) {
            MergeOutcome::Unsupported(reason) => reason,
            other => panic!("expected Unsupported for {existing:?}, got {other:?}"),
        }
    }

    const KEY: &str = "CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS";

    #[test]
    fn the_template_is_an_object_without_numbers_and_is_already_configured() {
        let text = template::settings_json();
        assert!(matches!(
            serde_json::from_str::<Value>(text),
            Ok(Value::Object(_))
        ));
        // The number guard assumes the template inserts no numeric tokens.
        assert!(scan(text).numbers.is_empty());
        assert_eq!(merge_settings(text), MergeOutcome::Unchanged);
        assert_eq!(detect_settings(text), Detection::Present);
    }

    #[test]
    fn unrelated_keys_do_not_stop_it_being_present() {
        let text = format!(r#"{{"z":1,"teammateMode":"tmux","env":{{"{KEY}":"1","X":"y"}}}}"#);
        assert_eq!(detect_settings(&text), Detection::Present);
    }

    #[test]
    fn blank_files_are_filled_from_the_template() {
        for existing in ["", "  \n", "\t\r\n", "{}"] {
            let text = merged(existing);
            assert_eq!(detect_settings(&text), Detection::Present, "{existing:?}");
            assert!(text.ends_with("}\n"));
            assert_eq!(
                detect_settings(existing),
                Detection::Missing,
                "{existing:?}"
            );
        }
        assert_eq!(unsupported("\u{feff}"), Unsupported::Unparseable);
    }

    #[test]
    fn missing_keys_are_added_at_the_end_keeping_order_and_values() {
        let text = merged(r#"{"zeta":1,"alpha":{"k":[1,2]},"env":{"A":"b"}}"#);
        let expected = format!(
            "{{\n  \"zeta\": 1,\n  \"alpha\": {{\n    \"k\": [\n      1,\n      2\n    ]\n  }},\n  \"env\": {{\n    \"A\": \"b\",\n    \"{KEY}\": \"1\"\n  }},\n  \"teammateMode\": \"tmux\"\n}}\n"
        );
        assert_eq!(text, expected);
        assert_eq!(merge_settings(&text), MergeOutcome::Unchanged);
    }

    #[test]
    fn a_different_value_is_a_conflict_with_the_template_key_path_only() {
        assert_eq!(
            merge_settings(r#"{"teammateMode":"SENTINEL"}"#),
            MergeOutcome::Conflict(vec!["teammateMode".to_string()])
        );
        assert_eq!(
            merge_settings(&format!(r#"{{"env":{{"{KEY}":1}}}}"#)),
            MergeOutcome::Conflict(vec![format!("env.{KEY}")])
        );
        for env in [r#""x""#, "null", "[]", "true", "1"] {
            assert_eq!(
                merge_settings(&format!(r#"{{"env":{env}}}"#)),
                MergeOutcome::Conflict(vec!["env".to_string()]),
                "{env}"
            );
        }
        let both = merge_settings(&format!(
            r#"{{"teammateMode":"in-process","env":{{"{KEY}":"0"}}}}"#
        ));
        assert_eq!(
            both,
            MergeOutcome::Conflict(vec!["teammateMode".to_string(), format!("env.{KEY}")])
        );
        assert_eq!(
            detect_settings(r#"{"teammateMode":"in-process"}"#),
            Detection::Missing
        );
        assert_eq!(
            detect_settings(&format!(
                r#"{{"teammateMode":"tmux","env":{{"{KEY}":true}}}}"#
            )),
            Detection::Missing
        );
    }

    #[test]
    fn conflicts_never_mention_values() {
        let MergeOutcome::Conflict(paths) = merge_settings(r#"{"teammateMode":"SENTINEL_V"}"#)
        else {
            panic!("expected a conflict");
        };
        assert!(paths.iter().all(|p| !p.contains("SENTINEL_V")));
    }

    #[test]
    fn invalid_json_is_refused() {
        for existing in [
            "\u{feff}{}",
            "// c\n{}",
            "/* c */ {}",
            r#"{"a":1,}"#,
            "garbage",
            r#"{"a":1} x"#,
            r#"{"f":1e400}"#,
            r#"{"s":"\ud800"}"#,
        ] {
            assert_eq!(
                unsupported(existing),
                Unsupported::Unparseable,
                "{existing:?}"
            );
            assert_eq!(
                detect_settings(existing),
                Detection::Unknown,
                "{existing:?}"
            );
        }
    }

    #[test]
    fn nesting_beyond_serde_jsons_limit_is_refused() {
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert_eq!(unsupported(&deep), Unsupported::Unparseable);
        let within = format!(r#"{{"a":{}{}}}"#, "[".repeat(100), "]".repeat(100));
        assert!(matches!(merge_settings(&within), MergeOutcome::Merged(_)));
    }

    #[test]
    fn a_top_level_that_is_not_an_object_is_refused() {
        for existing in ["[]", "null", r#""s""#, "1", "true"] {
            assert_eq!(
                unsupported(existing),
                Unsupported::NotObject,
                "{existing:?}"
            );
            assert_eq!(
                detect_settings(existing),
                Detection::Unknown,
                "{existing:?}"
            );
        }
    }

    #[test]
    fn duplicate_keys_are_refused_however_they_are_spelled() {
        for existing in [
            r#"{"a":1,"a":2}"#,
            r#"{"a":1,"\u0061":2}"#,
            r#"{"😀":1,"\ud83d\ude00":2}"#,
            r#"{"x":[{"k":1,"k":2}]}"#,
            r#"{"env":{},"env":{}}"#,
            r#"{"":1,"":2}"#,
            r#"{"teammateMode":"x","teammateMode":"tmux"}"#,
            r#"{"a":{"b":1,"b":1}}"#,
        ] {
            assert_eq!(
                unsupported(existing),
                Unsupported::DuplicateKeys,
                "{existing:?}"
            );
            assert_eq!(
                detect_settings(existing),
                Detection::Unknown,
                "{existing:?}"
            );
        }
        // The same key in different objects is fine.
        assert!(matches!(
            merge_settings(r#"{"a":{"k":1},"b":{"k":1}}"#),
            MergeOutcome::Merged(_)
        ));
    }

    #[test]
    fn numbers_that_would_change_are_refused() {
        for existing in [
            r#"{"n":12345678901234567890123}"#,
            r#"{"f":1E2}"#,
            r#"{"f":1e2}"#,
            r#"{"f":0.10}"#,
            r#"{"f":-0}"#,
            r#"{"f":1E+2}"#,
            r#"{"f":18446744073709551616}"#,
            r#"{"f":[1.50]}"#,
        ] {
            assert_eq!(
                unsupported(existing),
                Unsupported::NumberFormatting,
                "{existing:?}"
            );
            assert_eq!(
                detect_settings(existing),
                Detection::Missing,
                "{existing:?}"
            );
        }
    }

    #[test]
    fn numbers_that_survive_are_kept_byte_for_byte() {
        let text = merged(r#"{"n":18446744073709551615,"m":-5,"f":1.5}"#);
        assert!(text.contains("18446744073709551615"));
        assert!(text.contains("-5"));
        assert!(text.contains("1.5"));
    }

    #[test]
    fn numbers_inside_strings_are_not_numbers() {
        let text = merged(r#"{"a":"1E2 1e400 0.10"}"#);
        assert!(text.contains("1E2 1e400 0.10"));
    }

    #[test]
    fn unchanged_wins_over_number_formatting() {
        let text = format!(r#"{{"f":1E2,"teammateMode":"tmux","env":{{"{KEY}":"1"}}}}"#);
        assert_eq!(merge_settings(&text), MergeOutcome::Unchanged);
        assert_eq!(detect_settings(&text), Detection::Present);
    }

    #[test]
    fn string_escapes_are_normalized_but_values_are_kept() {
        let text = merged(r#"{"s":"\/\u00e9\n\"","__proto__":1,"":2}"#);
        assert!(text.contains(r#""s": "/é\n\"""#));
        assert!(text.contains(r#""__proto__": 1"#));
        assert!(text.contains(r#""": 2"#));
    }

    #[test]
    fn the_lexer_reports_numbers_keys_and_duplicates() {
        let found = scan(r#"{"a":[1,2.5e3,{"b":-1}],"c":"1 2","d":null}"#);
        assert_eq!(found.numbers, ["1", "2.5e3", "-1"]);
        assert_eq!(found.keys, 4);
        assert!(!found.duplicate);
        assert!(scan(r#"{"a":1,"a":2}"#).duplicate);
        assert!(!scan(r#"{"a":{"a":1}}"#).duplicate);
        assert!(!scan(r#"["a","a"]"#).duplicate);
    }

    #[test]
    fn unsupported_reasons_are_fixed_text() {
        for reason in [
            Unsupported::Unparseable,
            Unsupported::NotObject,
            Unsupported::DuplicateKeys,
            Unsupported::NumberFormatting,
            Unsupported::Unstable,
        ] {
            assert!(!reason.as_str().is_empty());
            assert_eq!(reason.to_string(), reason.as_str());
        }
    }
}
