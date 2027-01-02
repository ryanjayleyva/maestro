//! Pure decisions about a `CLAUDE.md` that already exists: does it have the
//! template's section, and what text would append it?
//!
//! Nothing here touches the file system. The caller (`install`) reads the file
//! within its safety limits and hands the text over; this module never sees a
//! path and never returns file content, only a verdict or text to add.
//!
//! What counts as configured is derived from the template itself, so a change
//! to the template changes what is expected here.

use crate::template::MergeDoc;

#[derive(Debug, PartialEq, Eq)]
pub enum Append {
    AlreadyPresent,
    /// Only the bytes to add after the existing content.
    Suffix(String),
    /// The result would not be recognized as configured on the next run.
    Unstable,
}

// ---------------------------------------------------------------- CLAUDE.md

/// Present when a line outside code fences and HTML comments is exactly the
/// template's section heading (trailing whitespace and a leading byte-order
/// mark aside).
pub fn is_configured(text: &str, doc: &MergeDoc) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let heading = doc.heading();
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
            return true;
        }
        if let Some(at) = line.find("<!--")
            && !line[at + 4..].contains("-->")
        {
            in_comment = true;
        }
    }
    false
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
pub fn append_suffix(existing: &str, doc: &MergeDoc) -> Append {
    if is_configured(existing, doc) {
        return Append::AlreadyPresent;
    }
    let mut suffix = format!("{}{}\n", separator(existing), doc.section);
    if uses_crlf(existing) {
        suffix = suffix.replace('\n', "\r\n");
    }
    let mut result = String::with_capacity(existing.len() + suffix.len());
    result.push_str(existing);
    result.push_str(&suffix);
    // An unclosed code fence, say, would swallow the section and make every
    // run append it again.
    if is_configured(&result, doc) {
        Append::Suffix(suffix)
    } else {
        Append::Unstable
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::CLAUDE_TMUX;

    fn doc() -> MergeDoc {
        CLAUDE_TMUX.merge_doc().unwrap()
    }

    // Shadow the real functions so each test reads against claude-tmux.
    fn is_configured(text: &str) -> bool {
        super::is_configured(text, &doc())
    }

    fn append_suffix(existing: &str) -> Append {
        super::append_suffix(existing, &doc())
    }

    fn heading() -> &'static str {
        doc().heading()
    }

    fn section() -> &'static str {
        doc().section
    }

    fn suffix(existing: &str) -> String {
        match append_suffix(existing) {
            Append::Suffix(text) => text,
            other => panic!("expected a suffix, got {other:?}"),
        }
    }

    // ---- CLAUDE.md detection

    #[test]
    fn two_backticks_are_not_a_fence() {
        assert!(is_configured(&format!("``\n{}\n", heading())));
    }

    #[test]
    fn a_closing_fence_with_trailing_text_keeps_the_fence_open() {
        let text = format!("```\n``` not a close\n{}\n```\n", heading());
        assert!(!is_configured(&text));
    }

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
            assert!(is_configured(&text), "{text:?}");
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
            assert!(!is_configured(&text), "{text:?}");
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
            assert!(!is_configured(&text), "{text:?}");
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
            assert!(is_configured(&text), "{text:?}");
        }
    }

    #[test]
    fn heading_inside_html_comments_does_not_count() {
        let h = heading();
        assert!(!is_configured(&format!("<!--\n{h}\n-->\n")));
        assert!(is_configured(&format!("<!-- note -->\n{h}\n")));
        assert!(!is_configured(&format!("<!-- open\n{h}\n")));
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
            assert!(is_configured(&result), "{existing:?}");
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
            assert_eq!(append_suffix(existing), Append::Unstable, "{existing:?}");
        }
    }
}
