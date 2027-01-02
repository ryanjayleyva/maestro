//! The templates maestro can install, embedded in the binary at compile time.
//!
//! A `Template` can only be built through `Template::new`, a `const fn` whose
//! checks run when the constant is evaluated. A template that would escape the
//! project, list a file twice, or name a file it does not install fails the
//! build instead of reaching a user's project.

#[derive(Debug, PartialEq, Eq)]
pub struct TemplateFile {
    /// Path relative to the project root the template is installed into.
    pub path: &'static str,
    pub contents: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Template {
    name: &'static str,
    files: &'static [TemplateFile],
    merge_doc: Option<&'static str>,
    settings: Option<&'static str>,
}

/// The doc `--merge` may append to: the section users add to their own copy.
#[derive(Debug, PartialEq, Eq)]
pub struct MergeDoc {
    pub path: &'static str,
    /// The doc without its top-level title. Has no trailing newline.
    pub section: &'static str,
}

impl MergeDoc {
    /// The section's `## ` heading line. Detection is derived from it, so it
    /// can never drift from what is installed.
    pub fn heading(&self) -> &'static str {
        self.section.lines().next().unwrap_or_default()
    }
}

/// Adding a template means a `templates/<name>/` directory, a `const` like
/// this one, and an entry in `ALL`.
pub const CLAUDE_TMUX: Template = Template::new(
    "claude-tmux",
    &[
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
    ],
    Some("CLAUDE.md"),
    Some(".claude/settings.local.json"),
);

pub const ALL: &[&Template] = &[&CLAUDE_TMUX];

pub fn find(name: &str) -> Option<&'static Template> {
    ALL.iter().copied().find(|template| template.name == name)
}

impl Template {
    /// `merge_doc` is the file `--merge` appends to; `settings` is the file
    /// users merge by hand. Both must be installed files, and not the same one.
    /// Panics at compile time (or at once, at run time) if anything is invalid.
    pub const fn new(
        name: &'static str,
        files: &'static [TemplateFile],
        merge_doc: Option<&'static str>,
        settings: Option<&'static str>,
    ) -> Template {
        assert!(!name.is_empty(), "a template needs a name");
        assert!(!files.is_empty(), "a template installs at least one file");

        let mut i = 0;
        while i < files.len() {
            assert!(is_clean_path(files[i].path), "unsafe or empty file path");
            assert!(
                ends_with_newline(files[i].contents),
                "files end with a newline"
            );
            let mut j = i + 1;
            while j < files.len() {
                assert!(!same(files[i].path, files[j].path), "file listed twice");
                j += 1;
            }
            i += 1;
        }

        if let Some(path) = merge_doc {
            match position(files, path) {
                Some(at) => assert!(
                    has_section(files[at].contents),
                    "the merge doc needs a `## ` section"
                ),
                None => panic!("the merge doc is not an installed file"),
            }
        }
        if let Some(path) = settings {
            assert!(
                position(files, path).is_some(),
                "settings is not an installed file"
            );
        }
        if let (Some(doc), Some(settings)) = (merge_doc, settings) {
            assert!(!same(doc, settings), "merge doc and settings are one file");
        }

        Template {
            name,
            files,
            merge_doc,
            settings,
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn files(&self) -> &'static [TemplateFile] {
        self.files
    }

    pub fn file(&self, path: &str) -> Option<&'static TemplateFile> {
        self.files.iter().find(|file| file.path == path)
    }

    pub fn merge_doc(&self) -> Option<MergeDoc> {
        let file = self.file(self.merge_doc?)?;
        Some(MergeDoc {
            path: file.path,
            section: section_without_title(file.contents),
        })
    }

    /// The file users merge by hand instead of having maestro touch it.
    pub fn settings(&self) -> Option<&'static TemplateFile> {
        self.file(self.settings?)
    }
}

/// From the first `## ` heading on; the whole text if there is none.
pub fn section_without_title(contents: &str) -> &str {
    match contents.find("\n## ") {
        Some(start) => contents[start + 1..].trim_end(),
        None => contents.trim_end(),
    }
}

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn position(files: &[TemplateFile], path: &str) -> Option<usize> {
    let mut i = 0;
    while i < files.len() {
        if same(files[i].path, path) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Relative, `/`-separated, with no empty, `.` or `..` segment and no `\`, so
/// a path can never leave the project it is joined onto.
const fn is_clean_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i <= bytes.len() {
        if i == bytes.len() || bytes[i] == b'/' {
            let len = i - start;
            if len == 0 || (len == 1 && bytes[start] == b'.') {
                return false;
            }
            if len == 2 && bytes[start] == b'.' && bytes[start + 1] == b'.' {
                return false;
            }
            start = i + 1;
        } else if bytes[i] == b'\\' {
            return false;
        }
        i += 1;
    }
    true
}

const fn ends_with_newline(text: &str) -> bool {
    let bytes = text.as_bytes();
    !bytes.is_empty() && bytes[bytes.len() - 1] == b'\n'
}

/// Whether a `## ` line follows some earlier line, as `section_without_title` needs.
const fn has_section(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i] == b'\n' && bytes[i + 1] == b'#' && bytes[i + 2] == b'#' && bytes[i + 3] == b' '
        {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use std::path::Path;

    fn template_dir(template: &Template) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("templates")
            .join(template.name())
    }

    // ---- the registry

    #[test]
    fn registry_names_are_unique_kebab_case_and_findable() {
        assert!(!ALL.is_empty());
        let names: HashSet<&str> = ALL.iter().map(|t| t.name()).collect();
        assert_eq!(names.len(), ALL.len());
        for template in ALL {
            let name = template.name();
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{name} is not kebab-case"
            );
            assert_eq!(find(name), Some(*template));
        }
        assert_eq!(find("nope"), None);
        assert_eq!(find(""), None);
        assert_eq!(find("CLAUDE-TMUX"), None);
    }

    #[test]
    fn every_template_directory_is_registered() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("templates");
        let mut on_disk: Vec<String> = fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        on_disk.sort();
        let mut registered: Vec<&str> = ALL.iter().map(|t| t.name()).collect();
        registered.sort();
        assert_eq!(on_disk, registered);
    }

    #[test]
    fn every_template_file_is_embedded_and_nothing_else() {
        for template in ALL {
            let root = template_dir(template);
            let mut on_disk = Vec::new();
            collect_files(&root, &root, &mut on_disk);
            on_disk.sort();
            let mut embedded: Vec<&str> = template.files().iter().map(|f| f.path).collect();
            embedded.sort();
            assert_eq!(on_disk, embedded, "{}", template.name());
        }
    }

    #[test]
    fn embedded_contents_match_the_files_on_disk() {
        for template in ALL {
            for file in template.files() {
                let on_disk = fs::read_to_string(template_dir(template).join(file.path)).unwrap();
                assert_eq!(on_disk, file.contents, "{}", file.path);
            }
        }
    }

    #[test]
    fn section_and_heading_are_well_formed() {
        for template in ALL {
            let Some(doc) = template.merge_doc() else {
                continue;
            };
            assert!(doc.section.starts_with("## "), "{}", doc.section);
            assert!(!doc.section.ends_with('\n'));
            assert!(!doc.section.lines().any(|l| l.starts_with("# ")));
            assert!(doc.heading().starts_with("## "));
            assert!(doc.section.starts_with(doc.heading()));
        }
    }

    #[test]
    fn merge_doc_has_no_at_sign() {
        // A bare `@path` would be an eager import that loads the docs README
        // into every session.
        for template in ALL {
            if let Some(doc) = template.merge_doc() {
                assert!(!template.file(doc.path).unwrap().contents.contains('@'));
            }
        }
    }

    #[test]
    fn settings_are_valid_looking_json_objects() {
        for template in ALL {
            if let Some(settings) = template.settings() {
                let text = settings.contents.trim();
                assert!(text.starts_with('{') && text.ends_with('}'));
            }
        }
    }

    #[test]
    fn hints_name_only_files_and_templates_that_exist() {
        // The docs a template installs tell users to run `maestro print`; every
        // such command must name a real template and one of its files.
        for template in ALL {
            for file in template.files() {
                for line in file.contents.lines() {
                    let Some(at) = line.find("maestro print ") else {
                        continue;
                    };
                    let mut words = line[at..].split_whitespace().skip(2);
                    let name = words.next().unwrap_or_default().trim_matches('`');
                    let named = find(name).unwrap_or_else(|| panic!("{}: {line}", file.path));
                    let path = words.next().unwrap_or_default().trim_matches('`');
                    assert!(named.file(path).is_some(), "{}: {line}", file.path);
                }
            }
        }
    }

    // ---- claude-tmux specifics

    #[test]
    fn claude_tmux_settings_enable_agent_teams() {
        let settings = CLAUDE_TMUX.settings().unwrap().contents;
        assert!(settings.contains("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS"));
        assert!(settings.contains("\"teammateMode\": \"tmux\""));
    }

    #[test]
    fn claude_tmux_heading_is_pinned() {
        assert_eq!(
            CLAUDE_TMUX.merge_doc().unwrap().heading(),
            "## Multi-agent orchestration (Claude Code agent teams + tmux)"
        );
    }

    #[test]
    fn claude_tmux_docs_readme_leads_with_rules_and_has_conditional_setup() {
        let readme = CLAUDE_TMUX
            .file("docs/agent-teams/README.md")
            .unwrap()
            .contents;
        let head: String = readme.lines().take(12).collect::<Vec<_>>().join("\n");
        assert!(head.contains("tmux window") && head.contains("validates"));
        assert!(!readme.contains("already done by this template"));
        let settings = CLAUDE_TMUX.settings().unwrap().contents;
        assert!(readme.contains(settings.trim_end()), "snippet drifted");
        assert!(readme.contains("teammateMode"));
    }

    #[test]
    fn section_drops_the_title_and_trailing_newlines() {
        assert_eq!(section_without_title("# T\n\n## S\nbody\n\n"), "## S\nbody");
        assert_eq!(section_without_title("plain\n"), "plain");
        assert_eq!(section_without_title(""), "");
    }

    // ---- construction rejects what would be unsafe or incoherent

    const GOOD: TemplateFile = TemplateFile {
        path: "a/b.md",
        contents: "# T\n\n## S\nbody\n",
    };

    fn file(path: &'static str, contents: &'static str) -> TemplateFile {
        TemplateFile { path, contents }
    }

    /// Leaked so test templates can be `&'static`; the process is short-lived.
    fn build(
        files: Vec<TemplateFile>,
        merge_doc: Option<&'static str>,
        settings: Option<&'static str>,
    ) -> Template {
        Template::new(
            "t",
            Box::leak(files.into_boxed_slice()),
            merge_doc,
            settings,
        )
    }

    #[test]
    fn a_valid_template_is_accepted() {
        let template = build(
            vec![GOOD, file("s.json", "{}\n")],
            Some("a/b.md"),
            Some("s.json"),
        );
        assert_eq!(template.merge_doc().unwrap().section, "## S\nbody");
        assert_eq!(template.settings().unwrap().path, "s.json");
        assert!(build(vec![GOOD], None, None).merge_doc().is_none());
    }

    #[test]
    #[should_panic(expected = "unsafe or empty file path")]
    fn parent_directory_paths_are_rejected() {
        build(vec![file("../x.md", "x\n")], None, None);
    }

    #[test]
    fn every_unsafe_path_shape_is_rejected() {
        for path in [
            "", "/abs", "a//b", "a/", "./a", "a/./b", "a/..", "..", ".", "a\\b", "/",
        ] {
            let result = std::panic::catch_unwind(|| build(vec![file(path, "x\n")], None, None));
            assert!(result.is_err(), "{path:?} was accepted");
        }
        for path in [
            "a",
            "a/b",
            ".claude/x.json",
            "a.b/c..d",
            "..x/y",
            "x/.hidden",
        ] {
            build(vec![file(path, "x\n")], None, None);
        }
    }

    #[test]
    #[should_panic(expected = "file listed twice")]
    fn duplicate_paths_are_rejected() {
        build(vec![GOOD, file("a/b.md", "y\n")], None, None);
    }

    #[test]
    #[should_panic(expected = "files end with a newline")]
    fn contents_without_a_final_newline_are_rejected() {
        build(vec![file("a", "no newline")], None, None);
    }

    #[test]
    #[should_panic(expected = "files end with a newline")]
    fn empty_contents_are_rejected() {
        build(vec![file("a", "")], None, None);
    }

    #[test]
    #[should_panic(expected = "at least one file")]
    fn a_template_without_files_is_rejected() {
        build(vec![], None, None);
    }

    #[test]
    #[should_panic(expected = "needs a name")]
    fn a_template_without_a_name_is_rejected() {
        Template::new("", &[], None, None);
    }

    #[test]
    #[should_panic(expected = "merge doc is not an installed file")]
    fn a_merge_doc_that_is_not_installed_is_rejected() {
        build(vec![GOOD], Some("other.md"), None);
    }

    #[test]
    #[should_panic(expected = "needs a `## ` section")]
    fn a_merge_doc_without_a_section_is_rejected() {
        build(vec![file("a.md", "# Only a title\n")], Some("a.md"), None);
    }

    #[test]
    #[should_panic(expected = "settings is not an installed file")]
    fn settings_that_are_not_installed_are_rejected() {
        build(vec![GOOD], None, Some("nope.json"));
    }

    #[test]
    #[should_panic(expected = "are one file")]
    fn the_merge_doc_and_settings_cannot_be_the_same_file() {
        build(vec![GOOD], Some("a/b.md"), Some("a/b.md"));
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
