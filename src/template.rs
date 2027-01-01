//! The claude-tmux template, embedded in the binary at compile time.

pub struct TemplateFile {
    /// Path relative to the project root the template is installed into.
    pub path: &'static str,
    pub contents: &'static str,
}

/// Every file the template installs. A new file under `templates/claude-tmux/`
/// must be listed here; `every_template_file_is_embedded` fails if it is not.
pub const FILES: &[TemplateFile] = &[
    TemplateFile {
        path: "CLAUDE.md",
        contents: include_str!("../templates/claude-tmux/CLAUDE.md"),
    },
    TemplateFile {
        path: ".claude/settings.local.json",
        contents: include_str!("../templates/claude-tmux/.claude/settings.local.json"),
    },
    TemplateFile {
        path: "docs/agent-teams/README.md",
        contents: include_str!("../templates/claude-tmux/docs/agent-teams/README.md"),
    },
];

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
