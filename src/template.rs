//! The claude-tmux template, embedded in the binary at compile time.

pub struct TemplateFile {
    /// Path relative to the project root the template is installed into.
    pub path: &'static str,
    pub contents: &'static str,
}

pub const CLAUDE_MD: &str = "CLAUDE.md";
pub const SETTINGS: &str = ".claude/settings.local.json";

/// Every file the template installs. A new file under `templates/claude-tmux/`
/// must be listed here; `every_template_file_is_embedded` fails if it is not.
pub const FILES: &[TemplateFile] = &[
    TemplateFile {
        path: CLAUDE_MD,
        contents: include_str!("../templates/claude-tmux/CLAUDE.md"),
    },
    TemplateFile {
        path: SETTINGS,
        contents: include_str!("../templates/claude-tmux/.claude/settings.local.json"),
    },
    TemplateFile {
        path: "docs/agent-teams/README.md",
        contents: include_str!("../templates/claude-tmux/docs/agent-teams/README.md"),
    },
];

/// The template's `CLAUDE.md` without its top-level title, for pasting into
/// a `CLAUDE.md` that already has its own. Has no trailing newline.
pub fn claude_md_section() -> &'static str {
    section_without_title(contents_of(CLAUDE_MD))
}

/// The section's heading line, e.g. `## Multi-agent orchestration (...)`.
/// Derived from the template so detection can never drift from what is installed.
pub fn claude_md_heading() -> &'static str {
    claude_md_section().lines().next().unwrap_or_default()
}

/// The template's `.claude/settings.local.json`, verbatim.
pub fn settings_json() -> &'static str {
    contents_of(SETTINGS)
}

/// From the first `## ` heading on; the whole text if there is none.
pub fn section_without_title(contents: &str) -> &str {
    match contents.find("\n## ") {
        Some(start) => contents[start + 1..].trim_end(),
        None => contents.trim_end(),
    }
}

fn contents_of(path: &str) -> &'static str {
    FILES
        .iter()
        .find(|f| f.path == path)
        .map(|f| f.contents)
        .expect("FILES lists CLAUDE_MD and SETTINGS; `accessors_find_their_files` checks it")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use std::path::{Component, Path};

    #[test]
    fn table_is_not_empty_and_contents_are_not_empty() {
        assert!(!FILES.is_empty());
        for file in FILES {
            assert!(!file.contents.is_empty(), "{} is empty", file.path);
        }
    }

    #[test]
    fn paths_are_relative_and_clean() {
        for file in FILES {
            let path = Path::new(file.path);
            assert!(!file.path.is_empty());
            assert!(
                path.components().all(|c| matches!(c, Component::Normal(_))),
                "{} has an absolute, `.`, or `..` component",
                file.path
            );
        }
    }

    #[test]
    fn paths_are_unique() {
        let unique: HashSet<&str> = FILES.iter().map(|f| f.path).collect();
        assert_eq!(unique.len(), FILES.len());
    }

    #[test]
    fn settings_file_enables_agent_teams() {
        let settings = FILES
            .iter()
            .find(|f| f.path == ".claude/settings.local.json")
            .map(|f| f.contents)
            .unwrap_or_default();
        assert!(settings.contains("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS"));
        assert!(settings.contains("\"teammateMode\": \"tmux\""));
    }

    #[test]
    fn accessors_find_their_files() {
        assert!(settings_json().contains("teammateMode"));
        let section = claude_md_section();
        assert!(section.starts_with("## "));
        assert!(!section.ends_with('\n'));
        assert!(!section.lines().any(|l| l.starts_with("# ")));
    }

    #[test]
    fn heading_is_the_first_line_of_the_section() {
        let heading = claude_md_heading();
        assert!(heading.starts_with("## "), "{heading}");
        assert!(!heading.contains('\n'));
        assert!(claude_md_section().starts_with(heading));
    }

    #[test]
    fn claude_md_heading_is_pinned() {
        assert_eq!(
            claude_md_heading(),
            "## Multi-agent orchestration (Claude Code agent teams + tmux)"
        );
    }

    #[test]
    fn template_claude_md_has_no_at_sign() {
        // A bare `@path` would be an eager import that loads the docs README
        // into every session.
        assert!(!contents_of(CLAUDE_MD).contains('@'));
    }

    #[test]
    fn docs_readme_leads_with_rules_and_has_conditional_setup() {
        let readme = contents_of("docs/agent-teams/README.md");
        let head: String = readme.lines().take(12).collect::<Vec<_>>().join("\n");
        assert!(head.contains("tmux window") && head.contains("validates"));
        assert!(!readme.contains("already done by this template"));
        assert!(
            readme.contains(settings_json().trim_end()),
            "snippet drifted"
        );
        assert!(readme.contains("teammateMode") && readme.contains("maestro print settings"));
    }

    #[test]
    fn section_drops_the_title_and_trailing_newlines() {
        assert_eq!(section_without_title("# T\n\n## S\nbody\n\n"), "## S\nbody");
        assert_eq!(section_without_title("plain\n"), "plain");
    }

    #[test]
    fn every_template_file_is_embedded() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/claude-tmux");
        let mut on_disk = Vec::new();
        collect_files(&root, &root, &mut on_disk);

        let embedded: HashSet<&str> = FILES.iter().map(|f| f.path).collect();
        assert!(!on_disk.is_empty());
        for path in &on_disk {
            assert!(embedded.contains(path.as_str()), "{path} is not embedded");
        }
        assert_eq!(on_disk.len(), embedded.len());
    }

    fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_files(root, &path, out);
            } else {
                let relative = path.strip_prefix(root).unwrap();
                out.push(relative.to_string_lossy().into_owned());
            }
        }
    }
}
