//! Writes the template's files into a project, and (only with `--merge`)
//! appends the section to a `CLAUDE.md` the user already has.
//!
//! This is the only module that touches the project directory. Existing files
//! are never rewritten: `CLAUDE.md` is the only one ever read, and with
//! `--merge` it is extended through an append-mode handle.

use crate::detect::{self, Append};
use crate::error::Error;
use crate::template::{MergeDoc, Template, TemplateFile};
use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Existing files larger than this are never read, and never grown past it.
const MAX_READ: u64 = 1024 * 1024;

#[derive(Debug)]
pub enum Outcome {
    /// The file did not exist and was written.
    Added,
    /// The file existed and was left alone. `configured` is only ever true for
    /// a `CLAUDE.md` that already has the template's section.
    Skipped { configured: bool },
    /// `--merge`: the template section was appended to `CLAUDE.md`.
    Appended,
    /// `--merge`: `CLAUDE.md` already has the section; nothing was written.
    Unchanged,
    /// `--merge`: refused as unsafe; the file is unchanged, manual steps apply.
    Manual(ManualReason),
    /// A write was attempted and failed.
    Failed(io::Error),
}

/// Why an append was refused. Fixed text only: never any file content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManualReason {
    Symlink,
    NotRegularFile,
    TooLarge,
    NotUtf8,
    Unreadable,
    /// E.g. an unclosed code fence would swallow the section.
    Unstable,
    ReadOnly,
    ChangedWhileRunning,
    WouldExceedLimit,
}

impl fmt::Display for ManualReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ManualReason::Symlink => "symlink",
            ManualReason::NotRegularFile => "not a regular file",
            ManualReason::TooLarge => "larger than 1 MiB",
            ManualReason::NotUtf8 => "not valid UTF-8",
            ManualReason::Unreadable => "could not be read",
            ManualReason::Unstable => "cannot be changed safely",
            ManualReason::ReadOnly => "read-only",
            ManualReason::ChangedWhileRunning => "changed while maestro was running",
            ManualReason::WouldExceedLimit => "would be larger than 1 MiB after appending",
        })
    }
}

#[derive(Debug)]
pub struct FileResult {
    pub path: &'static str,
    pub outcome: Outcome,
}

/// A file that cannot be written is reported as `Failed` and does not stop the others.
pub fn install(template: &Template, target: &Path, merge: bool) -> Result<Vec<FileResult>, Error> {
    check_target(target)?;
    Ok(template
        .files()
        .iter()
        .map(|file| FileResult {
            path: file.path,
            outcome: write_new(template, target, file, merge),
        })
        .collect())
}

/// The project root is never created silently: it must already be a directory.
fn check_target(target: &Path) -> Result<(), Error> {
    match fs::metadata(target) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(Error::TargetNotDirectory(target.to_path_buf())),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            Err(Error::TargetNotFound(target.to_path_buf()))
        }
        Err(source) => Err(Error::Io {
            path: target.to_path_buf(),
            source,
        }),
    }
}

/// `create_new` only guards the last path component, so a symlinked directory on
/// the way (say `.claude`) would send the write outside the target.
fn check_no_symlinked_dirs(target: &Path, file: &TemplateFile) -> io::Result<()> {
    let Some(parent) = Path::new(file.path).parent() else {
        return Ok(());
    };
    let mut relative = PathBuf::new();
    for component in parent.components() {
        relative.push(component);
        match fs::symlink_metadata(target.join(&relative)) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(io::Error::other(format!(
                    "{} is a symlink",
                    relative.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            // A file in the way shows up here as a bare "Not a directory".
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("cannot inspect {}: {error}", relative.display()),
                ));
            }
        }
    }
    Ok(())
}

fn write_new(template: &Template, target: &Path, file: &TemplateFile, merge: bool) -> Outcome {
    let destination = target.join(file.path);

    if let Err(error) = check_no_symlinked_dirs(target, file) {
        return Outcome::Failed(error);
    }

    // An existing file implies its parent exists, so this never creates
    // directories for a file that will be skipped.
    if let Some(parent) = destination.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        return Outcome::Failed(io::Error::new(
            error.kind(),
            format!("cannot create {}: {error}", parent.display()),
        ));
    }

    // `create_new` checks and creates in one atomic step, and refuses to write
    // through an existing symlink, so nothing already there is ever touched.
    let mut created = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination)
    {
        Ok(created) => created,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return existing(template, &destination, file, merge);
        }
        Err(error) => return Outcome::Failed(error),
    };

    match created.write_all(file.contents.as_bytes()) {
        Ok(()) => Outcome::Added,
        Err(error) => {
            // Remove the partial file we just created; it is ours to clean up.
            drop(created);
            let removed = fs::remove_file(&destination);
            Outcome::Failed(after_cleanup(error, removed, &destination))
        }
    }
}

/// Only the template's merge doc is ever opened. Every other existing file,
/// settings included, is skipped without being read.
fn existing(template: &Template, path: &Path, file: &TemplateFile, merge: bool) -> Outcome {
    let Some(doc) = template.merge_doc().filter(|doc| doc.path == file.path) else {
        return Outcome::Skipped { configured: false };
    };
    match (read_bounded(path), merge) {
        (Ok(snapshot), true) => append_section(&doc, path, &snapshot),
        (Ok(snapshot), false) => Outcome::Skipped {
            configured: detect::is_configured(&snapshot.text, &doc),
        },
        (Err(reason), true) => Outcome::Manual(reason),
        (Err(_), false) => Outcome::Skipped { configured: false },
    }
}

/// What was true of an existing file when it was read. Compared again right
/// before anything is written, so a file edited in between is left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    /// Device, inode, and change time (nanosecond precision).
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl Stamp {
    fn of(metadata: &Metadata) -> Stamp {
        Stamp {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            identity: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
        }
    }
}

struct Snapshot {
    text: String,
    stamp: Stamp,
}

fn refusal(error: &io::Error) -> ManualReason {
    match error.kind() {
        io::ErrorKind::NotFound => ManualReason::ChangedWhileRunning,
        _ => ManualReason::Unreadable,
    }
}

/// Reads a regular file of at most 1 MiB of UTF-8 text, or says why not.
///
/// The path is checked with `symlink_metadata` before it is opened (opening a
/// FIFO would block), and the opened handle must be the same file, so a path
/// swapped for a symlink in between is refused. The result is never printed.
fn read_bounded(path: &Path) -> Result<Snapshot, ManualReason> {
    let before = fs::symlink_metadata(path).map_err(|e| refusal(&e))?;
    if before.file_type().is_symlink() {
        return Err(ManualReason::Symlink);
    }
    if !before.is_file() {
        return Err(ManualReason::NotRegularFile);
    }
    if before.len() > MAX_READ {
        return Err(ManualReason::TooLarge);
    }

    let mut file = File::open(path).map_err(|e| refusal(&e))?;
    let opened = file.metadata().map_err(|e| refusal(&e))?;
    if !opened.is_file() || Stamp::of(&opened) != Stamp::of(&before) {
        return Err(ManualReason::ChangedWhileRunning);
    }

    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_READ + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| refusal(&e))?;
    if bytes.len() as u64 > MAX_READ {
        return Err(ManualReason::TooLarge);
    }
    let after = file.metadata().map_err(|e| refusal(&e))?;
    if Stamp::of(&after) != Stamp::of(&before) {
        return Err(ManualReason::ChangedWhileRunning);
    }
    let text = String::from_utf8(bytes).map_err(|_| ManualReason::NotUtf8)?;

    Ok(Snapshot {
        text,
        stamp: Stamp::of(&before),
    })
}

/// Writes only the new bytes, through an append-mode handle, so existing bytes
/// cannot be rewritten even by a bug here.
fn append_section(doc: &MergeDoc, path: &Path, snapshot: &Snapshot) -> Outcome {
    let suffix = match detect::append_suffix(&snapshot.text, doc) {
        Append::AlreadyPresent => return Outcome::Unchanged,
        Append::Unstable => return Outcome::Manual(ManualReason::Unstable),
        Append::Suffix(suffix) => suffix,
    };
    // Real bytes, after the separator and any CRLF conversion.
    if snapshot.text.len() as u64 + suffix.len() as u64 > MAX_READ {
        return Outcome::Manual(ManualReason::WouldExceedLimit);
    }

    // No `create`: a file that vanished is reported, never recreated.
    let mut file = match OpenOptions::new().append(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            return Outcome::Manual(ManualReason::ReadOnly);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Outcome::Manual(ManualReason::ChangedWhileRunning);
        }
        Err(error) => return Outcome::Failed(error),
    };
    // The separator in `suffix` depends on how the file ended when it was read.
    let opened = match file.metadata() {
        Ok(opened) => opened,
        Err(error) => return Outcome::Failed(error),
    };
    if !opened.is_file() || Stamp::of(&opened) != snapshot.stamp {
        return Outcome::Manual(ManualReason::ChangedWhileRunning);
    }
    // Root can open a read-only file; respect the flag anyway.
    if opened.permissions().readonly() {
        return Outcome::Manual(ManualReason::ReadOnly);
    }

    match file.write_all(suffix.as_bytes()) {
        Ok(()) => Outcome::Appended,
        // Never truncated back: a shorter file could drop someone else's bytes.
        Err(error) => Outcome::Failed(io::Error::new(
            error.kind(),
            format!("{error}; {} may end with a partial section", path.display()),
        )),
    }
}

/// The write error is the cause worth reporting; a failed cleanup is added only
/// because it leaves a partial file the user must remove.
fn after_cleanup(write_error: io::Error, removed: io::Result<()>, path: &Path) -> io::Error {
    match removed {
        Ok(()) => write_error,
        Err(_) => io::Error::new(
            write_error.kind(),
            format!(
                "{write_error}; a partial file was left at {}",
                path.display()
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::template::CLAUDE_TMUX;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A unique directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> TempDir {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("maestro-test-{}-{unique}", std::process::id()));
            fs::create_dir(&path).unwrap();
            TempDir(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const TEST: Template = Template::new(
        "test",
        &[
            TemplateFile {
                path: "CLAUDE.md",
                contents: "claude\n",
            },
            TemplateFile {
                path: "docs/agent-teams/README.md",
                contents: "docs\n",
            },
        ],
        None,
        None,
    );

    fn doc() -> MergeDoc {
        CLAUDE_TMUX.merge_doc().unwrap()
    }

    fn outcomes(results: &[FileResult]) -> Vec<&'static str> {
        results
            .iter()
            .map(|r| match r.outcome {
                Outcome::Added => "added",
                Outcome::Skipped { .. } => "skipped",
                Outcome::Failed(_) => "failed",
                Outcome::Appended | Outcome::Unchanged | Outcome::Manual(_) => "merge",
            })
            .collect()
    }

    #[test]
    fn fresh_target_adds_every_file_with_its_contents() {
        let dir = TempDir::new();
        let results = install(&TEST, dir.path(), false).unwrap();

        assert_eq!(outcomes(&results), ["added", "added"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
            "claude\n"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("docs/agent-teams/README.md")).unwrap(),
            "docs\n"
        );
    }

    #[test]
    fn results_follow_template_order_and_count() {
        let dir = TempDir::new();
        let results = install(&TEST, dir.path(), false).unwrap();

        let paths: Vec<&str> = results.iter().map(|r| r.path).collect();
        assert_eq!(paths, ["CLAUDE.md", "docs/agent-teams/README.md"]);
    }

    #[test]
    fn existing_file_is_skipped_and_left_unchanged() {
        let dir = TempDir::new();
        fs::write(dir.path().join("CLAUDE.md"), "mine").unwrap();

        let results = install(&TEST, dir.path(), false).unwrap();

        assert_eq!(outcomes(&results), ["skipped", "added"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn running_twice_changes_nothing_the_second_time() {
        let dir = TempDir::new();
        install(&TEST, dir.path(), false).unwrap();
        let results = install(&TEST, dir.path(), false).unwrap();

        assert_eq!(outcomes(&results), ["skipped", "skipped"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
            "claude\n"
        );
    }

    #[test]
    fn missing_target_is_an_error() {
        let dir = TempDir::new();
        let missing = dir.path().join("nope");

        let error = install(&TEST, &missing, false).unwrap_err();

        assert!(matches!(error, Error::TargetNotFound(_)));
        assert!(!missing.exists(), "the target must not be created");
    }

    #[test]
    fn target_that_is_a_file_is_an_error() {
        let dir = TempDir::new();
        let file = dir.path().join("file");
        fs::write(&file, "x").unwrap();

        let error = install(&TEST, &file, false).unwrap_err();

        assert!(matches!(error, Error::TargetNotDirectory(_)));
    }

    #[test]
    fn a_failed_write_is_reported_and_the_others_continue() {
        let dir = TempDir::new();
        // A file named `docs` blocks creating `docs/agent-teams/`.
        fs::write(dir.path().join("docs"), "in the way").unwrap();

        let results = install(&TEST, dir.path(), false).unwrap();

        assert_eq!(outcomes(&results), ["added", "failed"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("docs")).unwrap(),
            "in the way"
        );
        let Outcome::Failed(error) = &results[1].outcome else {
            panic!("expected a failure");
        };
        let message = error.to_string();
        assert!(message.contains("docs"), "{message}");
        assert!(message.contains("Not a directory"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn read_only_directory_fails_without_panicking() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();

        // Root ignores directory permissions; probe instead of assuming.
        let probe = dir.path().join("probe");
        let privileged = fs::write(&probe, "").is_ok();
        if privileged {
            fs::remove_file(&probe).unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
            eprintln!("skipped: permission checks do not apply to this user");
            return;
        }

        let results = install(&TEST, dir.path(), false).unwrap();

        // Restore first so `TempDir` can clean up even if an assert fails.
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(outcomes(&results), ["failed", "failed"]);
    }

    #[cfg(unix)]
    #[test]
    fn existing_symlink_is_skipped_and_not_written_through() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new();
        let outside = TempDir::new();
        let victim = outside.path().join("victim");
        symlink(&victim, dir.path().join("CLAUDE.md")).unwrap();

        let results = install(&TEST, dir.path(), false).unwrap();

        assert_eq!(outcomes(&results), ["skipped", "added"]);
        assert!(
            !victim.exists(),
            "a dangling symlink must not be written through"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_directory_is_not_written_through() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new();
        let outside = TempDir::new();
        symlink(outside.path(), dir.path().join("docs")).unwrap();

        let results = install(&TEST, dir.path(), false).unwrap();

        assert_eq!(outcomes(&results), ["added", "failed"]);
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        let Outcome::Failed(error) = &results[1].outcome else {
            panic!("expected a failure");
        };
        assert!(error.to_string().contains("docs is a symlink"), "{error}");
    }

    #[test]
    fn failed_cleanup_reports_the_partial_file() {
        let write_error = io::Error::new(io::ErrorKind::StorageFull, "disk full");
        let removed = Err(io::Error::from(io::ErrorKind::PermissionDenied));

        let error = after_cleanup(write_error, removed, Path::new("/p/CLAUDE.md"));

        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        let message = error.to_string();
        assert!(message.contains("disk full"), "{message}");
        assert!(message.contains("/p/CLAUDE.md"), "{message}");
    }

    #[test]
    fn successful_cleanup_keeps_the_write_error() {
        let write_error = io::Error::new(io::ErrorKind::StorageFull, "disk full");

        let error = after_cleanup(write_error, Ok(()), Path::new("/p/CLAUDE.md"));

        assert_eq!(error.to_string(), "disk full");
    }

    #[test]
    fn existing_real_directories_are_reused() {
        let dir = TempDir::new();
        fs::create_dir_all(dir.path().join("docs/agent-teams")).unwrap();

        let results = install(&TEST, dir.path(), false).unwrap();

        assert_eq!(outcomes(&results), ["added", "added"]);
    }

    // ---- existing files ----

    const SETTINGS_PATH: &str = ".claude/settings.local.json";

    fn outcome_of<'a>(results: &'a [FileResult], path: &str) -> &'a Outcome {
        &results.iter().find(|r| r.path == path).unwrap().outcome
    }

    fn read(dir: &TempDir, path: &str) -> String {
        fs::read_to_string(dir.path().join(path)).unwrap()
    }

    fn claude_md_with(text: impl AsRef<[u8]>) -> TempDir {
        let dir = TempDir::new();
        fs::write(dir.path().join("CLAUDE.md"), text).unwrap();
        dir
    }

    /// Length of the suffix appended to text with no final newline.
    fn suffix_len() -> usize {
        match detect::append_suffix("a", &doc()) {
            Append::Suffix(suffix) => suffix.len(),
            other => panic!("expected a suffix, got {other:?}"),
        }
    }

    #[test]
    fn a_vanished_file_is_reported_as_changed_not_unreadable() {
        let dir = TempDir::new();
        let missing = dir.path().join("CLAUDE.md");
        assert_eq!(
            read_bounded(&missing).err(),
            Some(ManualReason::ChangedWhileRunning)
        );
    }

    #[test]
    fn merge_follows_the_templates_own_doc_path_not_a_fixed_name() {
        const OTHER: Template = Template::new(
            "other",
            &[
                TemplateFile {
                    path: "AGENTS.md",
                    contents: "# Title

## Other section
body
",
                },
                TemplateFile {
                    path: "CLAUDE.md",
                    contents: "## Not special here
",
                },
            ],
            Some("AGENTS.md"),
            Some("CLAUDE.md"),
        );
        let dir = TempDir::new();
        fs::write(dir.path().join("AGENTS.md"), "# mine\n").unwrap();
        fs::write(dir.path().join("CLAUDE.md"), "# mine too\n").unwrap();

        let results = install(&OTHER, dir.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&results, "AGENTS.md"),
            Outcome::Appended
        ));
        assert_eq!(
            read(&dir, "AGENTS.md"),
            "# mine\n\n## Other section\nbody\n"
        );
        // Only the template's own doc is ever read or merged.
        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Skipped { configured: false }
        ));
        assert_eq!(read(&dir, "CLAUDE.md"), "# mine too\n");

        let again = install(&OTHER, dir.path(), true).unwrap();
        assert!(matches!(
            outcome_of(&again, "AGENTS.md"),
            Outcome::Unchanged
        ));
    }

    #[test]
    fn without_merge_claude_md_is_detected_and_never_modified() {
        let dir = claude_md_with("# mine\n");
        let results = install(&CLAUDE_TMUX, dir.path(), false).unwrap();
        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Skipped { configured: false }
        ));
        assert_eq!(read(&dir, "CLAUDE.md"), "# mine\n");

        let fresh = TempDir::new();
        install(&CLAUDE_TMUX, fresh.path(), false).unwrap();
        let again = install(&CLAUDE_TMUX, fresh.path(), false).unwrap();
        assert!(matches!(
            outcome_of(&again, "CLAUDE.md"),
            Outcome::Skipped { configured: true }
        ));
    }

    #[test]
    fn existing_settings_are_skipped_and_never_modified_with_or_without_merge() {
        let dir = TempDir::new();
        fs::create_dir(dir.path().join(".claude")).unwrap();
        fs::write(dir.path().join(SETTINGS_PATH), "{\"a\": // not json\n").unwrap();

        for merge in [false, true] {
            let results = install(&CLAUDE_TMUX, dir.path(), merge).unwrap();
            assert!(matches!(
                outcome_of(&results, SETTINGS_PATH),
                Outcome::Skipped { configured: false }
            ));
            assert_eq!(read(&dir, SETTINGS_PATH), "{\"a\": // not json\n");
        }
    }

    #[test]
    fn merge_appends_the_section_and_keeps_existing_bytes() {
        for existing in [
            "",
            "# mine",
            "# mine\n",
            "# mine\n\n",
            "# mine\r\n",
            "\u{feff}# mine",
        ] {
            let dir = claude_md_with(existing);

            let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();

            assert!(matches!(
                outcome_of(&results, "CLAUDE.md"),
                Outcome::Appended
            ));
            let now = read(&dir, "CLAUDE.md");
            assert!(now.starts_with(existing), "{existing:?} was rewritten");
            assert!(now.len() > existing.len());
        }
    }

    #[test]
    fn merge_append_is_idempotent() {
        let dir = claude_md_with("# mine\n");
        install(&CLAUDE_TMUX, dir.path(), true).unwrap();
        let once = read(&dir, "CLAUDE.md");

        let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Unchanged
        ));
        assert_eq!(read(&dir, "CLAUDE.md"), once);
    }

    #[test]
    fn an_unclosed_fence_is_refused() {
        let dir = claude_md_with("```\nopen\n");
        let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();
        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Manual(ManualReason::Unstable)
        ));
        assert_eq!(read(&dir, "CLAUDE.md"), "```\nopen\n");
    }

    #[test]
    fn oversized_and_non_utf8_files_are_refused() {
        let big = claude_md_with(vec![b'a'; 1024 * 1024 + 1]);
        let bad = claude_md_with([0xff, 0xfe, b'x']);

        let merged = install(&CLAUDE_TMUX, big.path(), true).unwrap();
        let plain = install(&CLAUDE_TMUX, big.path(), false).unwrap();
        let non_utf8 = install(&CLAUDE_TMUX, bad.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&merged, "CLAUDE.md"),
            Outcome::Manual(ManualReason::TooLarge)
        ));
        assert!(matches!(
            outcome_of(&plain, "CLAUDE.md"),
            Outcome::Skipped { configured: false }
        ));
        assert!(matches!(
            outcome_of(&non_utf8, "CLAUDE.md"),
            Outcome::Manual(ManualReason::NotUtf8)
        ));
    }

    #[test]
    fn append_that_exactly_fits_one_mib_is_written() {
        let dir = claude_md_with(vec![b'a'; 1024 * 1024 - suffix_len()]);

        let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Appended
        ));
        let size = fs::metadata(dir.path().join("CLAUDE.md")).unwrap().len();
        assert_eq!(size, 1024 * 1024);
    }

    #[test]
    fn append_one_byte_over_one_mib_is_refused() {
        let existing = vec![b'a'; 1024 * 1024 - suffix_len() + 1];
        let dir = claude_md_with(&existing);

        let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Manual(ManualReason::WouldExceedLimit)
        ));
        assert_eq!(fs::read(dir.path().join("CLAUDE.md")).unwrap(), existing);
    }

    #[test]
    fn crlf_suffix_is_counted_after_conversion() {
        // "a\r\n" ends in CRLF, so the suffix is CRLF-converted and longer.
        let base = "a\r\n";
        let Append::Suffix(suffix) = detect::append_suffix(base, &doc()) else {
            panic!("expected a suffix");
        };
        let padding = 1024 * 1024 - base.len() - suffix.len();
        let fits = claude_md_with(format!("{}\r\n", "a".repeat(padding + 1)));
        let over = claude_md_with(format!("{}\r\n", "a".repeat(padding + 2)));

        let fits_results = install(&CLAUDE_TMUX, fits.path(), true).unwrap();
        let over_results = install(&CLAUDE_TMUX, over.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&fits_results, "CLAUDE.md"),
            Outcome::Appended
        ));
        assert!(matches!(
            outcome_of(&over_results, "CLAUDE.md"),
            Outcome::Manual(ManualReason::WouldExceedLimit)
        ));
    }

    #[test]
    fn a_file_of_exactly_one_mib_is_read() {
        let dir = claude_md_with(vec![b'a'; 1024 * 1024]);
        let results = install(&CLAUDE_TMUX, dir.path(), false).unwrap();
        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Skipped { configured: false }
        ));
    }

    #[test]
    fn a_stale_snapshot_is_never_appended_to_a_changed_file() {
        let dir = claude_md_with("# mine");
        let path = dir.path().join("CLAUDE.md");
        let snapshot = read_bounded(&path).unwrap();
        fs::write(&path, "# mine, edited meanwhile").unwrap();

        let outcome = append_section(&doc(), &path, &snapshot);

        assert!(matches!(
            outcome,
            Outcome::Manual(ManualReason::ChangedWhileRunning)
        ));
        assert_eq!(read(&dir, "CLAUDE.md"), "# mine, edited meanwhile");
    }

    #[test]
    fn a_file_that_vanished_is_not_recreated_by_append() {
        let dir = claude_md_with("# mine");
        let path = dir.path().join("CLAUDE.md");
        let snapshot = read_bounded(&path).unwrap();
        fs::remove_file(&path).unwrap();

        let outcome = append_section(&doc(), &path, &snapshot);

        assert!(matches!(
            outcome,
            Outcome::Manual(ManualReason::ChangedWhileRunning)
        ));
        assert!(!path.exists());
    }

    #[test]
    fn display_of_every_reason_is_fixed_text() {
        assert_eq!(ManualReason::Symlink.to_string(), "symlink");
        assert_eq!(ManualReason::TooLarge.to_string(), "larger than 1 MiB");
        assert_eq!(ManualReason::ReadOnly.to_string(), "read-only");
        assert_eq!(
            ManualReason::WouldExceedLimit.to_string(),
            "would be larger than 1 MiB after appending"
        );
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::{PermissionsExt, symlink};

        #[test]
        fn symlinked_claude_md_is_refused_and_not_followed() {
            let dir = TempDir::new();
            let outside = TempDir::new();
            let theirs = outside.path().join("claude");
            fs::write(&theirs, "# theirs").unwrap();
            symlink(&theirs, dir.path().join("CLAUDE.md")).unwrap();

            let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();

            assert!(matches!(
                outcome_of(&results, "CLAUDE.md"),
                Outcome::Manual(ManualReason::Symlink)
            ));
            assert_eq!(fs::read_to_string(&theirs).unwrap(), "# theirs");
        }

        #[test]
        fn symlinked_settings_are_skipped_without_being_read_or_written() {
            let dir = TempDir::new();
            let outside = TempDir::new();
            fs::create_dir(dir.path().join(".claude")).unwrap();
            let real = outside.path().join("settings");
            fs::write(&real, "{}").unwrap();
            let dangling = outside.path().join("nowhere");
            symlink(&real, dir.path().join(SETTINGS_PATH)).unwrap();

            for merge in [false, true] {
                let results = install(&CLAUDE_TMUX, dir.path(), merge).unwrap();
                assert!(matches!(
                    outcome_of(&results, SETTINGS_PATH),
                    Outcome::Skipped { configured: false }
                ));
            }
            assert_eq!(fs::read_to_string(&real).unwrap(), "{}");

            fs::remove_file(dir.path().join(SETTINGS_PATH)).unwrap();
            symlink(&dangling, dir.path().join(SETTINGS_PATH)).unwrap();
            let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();
            assert!(matches!(
                outcome_of(&results, SETTINGS_PATH),
                Outcome::Skipped { configured: false }
            ));
            assert!(!dangling.exists());
        }

        #[test]
        fn a_symlinked_claude_directory_is_never_read_or_written() {
            let dir = TempDir::new();
            let outside = TempDir::new();
            fs::write(outside.path().join("settings.local.json"), "{}").unwrap();
            symlink(outside.path(), dir.path().join(".claude")).unwrap();

            let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();

            assert!(matches!(
                outcome_of(&results, SETTINGS_PATH),
                Outcome::Failed(_)
            ));
            assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1);
        }

        #[test]
        fn a_fifo_is_refused_without_blocking() {
            let dir = TempDir::new();
            let made = std::process::Command::new("mkfifo")
                .arg(dir.path().join("CLAUDE.md"))
                .status();
            if !made.is_ok_and(|s| s.success()) {
                eprintln!("skipped: mkfifo unavailable");
                return;
            }

            let merged = install(&CLAUDE_TMUX, dir.path(), true).unwrap();
            let plain = install(&CLAUDE_TMUX, dir.path(), false).unwrap();

            assert!(matches!(
                outcome_of(&merged, "CLAUDE.md"),
                Outcome::Manual(ManualReason::NotRegularFile)
            ));
            assert!(matches!(
                outcome_of(&plain, "CLAUDE.md"),
                Outcome::Skipped { configured: false }
            ));
        }

        #[test]
        fn a_hard_linked_claude_md_is_appended_in_place() {
            let dir = claude_md_with("# mine\n");
            let path = dir.path().join("CLAUDE.md");
            let link = dir.path().join("other-name");
            fs::hard_link(&path, &link).unwrap();

            let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();

            assert!(matches!(
                outcome_of(&results, "CLAUDE.md"),
                Outcome::Appended
            ));
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                fs::read_to_string(&link).unwrap()
            );
        }

        #[test]
        fn append_is_refused_when_only_the_change_time_moved() {
            let dir = claude_md_with("# mine\n");
            let path = dir.path().join("CLAUDE.md");
            let snapshot = read_bounded(&path).unwrap();

            // A mode change moves ctime but not the length or mtime. The pause
            // outlasts coarse file system clocks.
            std::thread::sleep(std::time::Duration::from_millis(50));
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

            assert!(matches!(
                append_section(&doc(), &path, &snapshot),
                Outcome::Manual(ManualReason::ChangedWhileRunning)
            ));
            assert_eq!(fs::read_to_string(&path).unwrap(), "# mine\n");
        }

        #[test]
        fn read_only_claude_md_is_refused_even_for_privileged_users() {
            let dir = claude_md_with("# mine\n");
            let path = dir.path().join("CLAUDE.md");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();

            let results = install(&CLAUDE_TMUX, dir.path(), true).unwrap();

            assert!(matches!(
                outcome_of(&results, "CLAUDE.md"),
                Outcome::Manual(ManualReason::ReadOnly)
            ));
            assert_eq!(fs::read_to_string(&path).unwrap(), "# mine\n");
        }
    }
}
