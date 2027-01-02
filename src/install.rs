//! Writes the template's files into a project, and (only with `--merge`)
//! extends two files the user may already have.
//!
//! This is the only module that touches the project directory: it creates new
//! files, reads existing ones for detection, and merges. Nothing existing is
//! ever modified unless `merge` is true, and then only `CLAUDE.md` (append
//! only) and `.claude/settings.local.json` (temp file + atomic rename).

use crate::detect::{self, Append, Detection, MergeOutcome, Unsupported};
use crate::error::Error;
use crate::template::{self, TemplateFile};
use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Existing files larger than this are never read.
const MAX_READ: u64 = 1024 * 1024;
/// Temp names tried before giving up (`create_new` makes each attempt safe).
const TEMP_ATTEMPTS: u32 = 16;

#[derive(Debug)]
pub enum Outcome {
    /// The file did not exist and was written.
    Added,
    /// The file existed and was left alone (no `--merge`, or no detector).
    Skipped(Detection),
    /// `--merge`: the template section was appended to `CLAUDE.md`.
    Appended,
    /// `--merge`: the settings file was rewritten with the missing keys.
    Merged,
    /// `--merge`: the file already looks configured; nothing was written.
    Unchanged,
    /// `--merge`: a key holds a different value; dotted template key paths.
    /// The file is unchanged and the user's values are never reported.
    Conflict(Vec<String>),
    /// `--merge`: refused as unsafe; the file is unchanged, manual steps apply.
    Manual(ManualReason),
    /// A write was attempted and failed.
    Failed(io::Error),
}

/// Why a merge was refused. Fixed text only: never any file content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManualReason {
    Symlink,
    NotRegularFile,
    TooLarge,
    NotUtf8,
    Unreadable,
    Unsupported(Unsupported),
    ReadOnly,
    HardLinked,
    OwnerMismatch,
    Platform,
    ChangedWhileRunning,
}

impl fmt::Display for ManualReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManualReason::Symlink => f.write_str("symlink"),
            ManualReason::NotRegularFile => f.write_str("not a regular file"),
            ManualReason::TooLarge => f.write_str("larger than 1 MiB"),
            ManualReason::NotUtf8 => f.write_str("not valid UTF-8"),
            ManualReason::Unreadable => f.write_str("could not be read"),
            ManualReason::Unsupported(reason) => reason.fmt(f),
            ManualReason::ReadOnly => f.write_str("read-only"),
            ManualReason::HardLinked => f.write_str("hard-linked"),
            ManualReason::OwnerMismatch => f.write_str("owned by another user"),
            ManualReason::Platform => f.write_str("merging is not supported on this platform"),
            ManualReason::ChangedWhileRunning => f.write_str("changed while maestro was running"),
        }
    }
}

#[derive(Debug)]
pub struct FileResult {
    pub path: &'static str,
    pub outcome: Outcome,
}

/// A file that cannot be written is reported as `Failed` and does not stop the others.
pub fn install(target: &Path, merge: bool) -> Result<Vec<FileResult>, Error> {
    install_files(target, template::FILES, merge)
}

fn install_files(
    target: &Path,
    files: &[TemplateFile],
    merge: bool,
) -> Result<Vec<FileResult>, Error> {
    check_target(target)?;
    Ok(files
        .iter()
        .map(|file| FileResult {
            path: file.path,
            outcome: write_new(target, file, merge),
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

fn write_new(target: &Path, file: &TemplateFile, merge: bool) -> Outcome {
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
            return existing(target, file, merge);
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

// ---- existing files: detection and (opt-in) merge ----

/// What a file's text is checked for. Files without a detector are skipped.
#[derive(Clone, Copy)]
enum Kind {
    ClaudeMd,
    Settings,
}

fn existing(target: &Path, file: &TemplateFile, merge: bool) -> Outcome {
    let kind = match file.path {
        template::CLAUDE_MD => Kind::ClaudeMd,
        template::SETTINGS => Kind::Settings,
        _ => return Outcome::Skipped(Detection::Unknown),
    };
    if merge && !cfg!(unix) {
        return Outcome::Manual(ManualReason::Platform);
    }

    let path = target.join(file.path);
    let snapshot = match read_bounded(&path) {
        Ok(snapshot) => snapshot,
        Err(reason) if merge => return Outcome::Manual(reason),
        Err(_) => return Outcome::Skipped(Detection::Unknown),
    };

    match (kind, merge) {
        (Kind::ClaudeMd, false) => Outcome::Skipped(detect::detect_claude_md(&snapshot.text)),
        (Kind::Settings, false) => Outcome::Skipped(detect::detect_settings(&snapshot.text)),
        (Kind::ClaudeMd, true) => append_section(&path, &snapshot),
        (Kind::Settings, true) => merge_into_settings(target, file, &path, &snapshot),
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
    permissions: fs::Permissions,
    owner: Option<(u32, u32)>,
    hard_linked: bool,
}

#[cfg(unix)]
fn owner_of(metadata: &Metadata) -> Option<(u32, u32)> {
    Some((metadata.uid(), metadata.gid()))
}

#[cfg(not(unix))]
fn owner_of(_: &Metadata) -> Option<(u32, u32)> {
    None
}

#[cfg(unix)]
fn is_hard_linked(metadata: &Metadata) -> bool {
    metadata.nlink() > 1
}

#[cfg(not(unix))]
fn is_hard_linked(_: &Metadata) -> bool {
    false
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
        permissions: before.permissions(),
        owner: owner_of(&before),
        hard_linked: is_hard_linked(&before),
    })
}

// ---- CLAUDE.md: append only ----

/// Writes only the new bytes, through an append-mode handle, so existing bytes
/// cannot be rewritten even by a bug here.
fn append_section(path: &Path, snapshot: &Snapshot) -> Outcome {
    let suffix = match detect::append_suffix(&snapshot.text) {
        Append::AlreadyPresent => return Outcome::Unchanged,
        Append::Unsupported(reason) => return Outcome::Manual(ManualReason::Unsupported(reason)),
        Append::Suffix(suffix) => suffix,
    };
    if snapshot.permissions.readonly() {
        return Outcome::Manual(ManualReason::ReadOnly);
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
    match file.metadata() {
        Ok(opened) if opened.is_file() && Stamp::of(&opened) == snapshot.stamp => {}
        Ok(_) => return Outcome::Manual(ManualReason::ChangedWhileRunning),
        Err(error) => return Outcome::Failed(error),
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

// ---- settings.local.json: temp file + atomic rename ----

fn merge_into_settings(
    target: &Path,
    file: &TemplateFile,
    path: &Path,
    snapshot: &Snapshot,
) -> Outcome {
    match detect::merge_settings(&snapshot.text) {
        MergeOutcome::Unchanged => Outcome::Unchanged,
        MergeOutcome::Conflict(keys) => Outcome::Conflict(keys),
        MergeOutcome::Unsupported(reason) => Outcome::Manual(ManualReason::Unsupported(reason)),
        MergeOutcome::Merged(text) => replace_settings(target, file, path, snapshot, &text),
    }
}

/// Why a replace stopped after the temp file existed.
enum Abort {
    Manual(ManualReason),
    Io(io::Error),
}

impl From<io::Error> for Abort {
    fn from(error: io::Error) -> Abort {
        Abort::Io(error)
    }
}

fn replace_settings(
    target: &Path,
    file: &TemplateFile,
    path: &Path,
    snapshot: &Snapshot,
    text: &str,
) -> Outcome {
    // Every refusal that does not need the temp file comes first, so a crash
    // can only leave a temp behind once the merge is known to be safe.
    if snapshot.permissions.readonly() {
        return Outcome::Manual(ManualReason::ReadOnly);
    }
    if snapshot.hard_linked {
        return Outcome::Manual(ManualReason::HardLinked);
    }
    if let Err(error) = check_no_symlinked_dirs(target, file) {
        return Outcome::Failed(error);
    }

    let (handle, temp) = match create_temp(path) {
        Ok(created) => created,
        Err(error) => {
            return Outcome::Failed(io::Error::new(
                error.kind(),
                format!(
                    "cannot create a temporary file next to {}: {error}; it was not changed",
                    path.display()
                ),
            ));
        }
    };

    match write_and_swap(handle, &temp, path, (target, file), snapshot, text) {
        Ok(()) => Outcome::Merged,
        Err(abort) => {
            let removed = fs::remove_file(&temp);
            match (abort, removed) {
                (Abort::Manual(reason), Ok(())) => Outcome::Manual(reason),
                (Abort::Manual(reason), Err(_)) => Outcome::Failed(io::Error::other(format!(
                    "{reason}; a temporary file was left at {}",
                    temp.display()
                ))),
                (Abort::Io(error), removed) => {
                    Outcome::Failed(after_cleanup(error, removed, &temp))
                }
            }
        }
    }
}

/// `.settings.local.json.maestro-<pid>-<attempt>` beside the file, so the final
/// rename stays on one filesystem. Created with `create_new`, so an existing
/// name (a stale temp from a crash, say) is skipped, never opened or removed.
fn temp_path(path: &Path, attempt: u32) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.maestro-{}-{attempt}", std::process::id()))
}

fn create_temp(path: &Path) -> io::Result<(File, PathBuf)> {
    for attempt in 0..TEMP_ATTEMPTS {
        let temp = temp_path(path, attempt);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // Private until the original permissions are applied after the write.
        #[cfg(unix)]
        options.mode(0o600);
        match options.open(&temp) {
            Ok(file) => return Ok((file, temp)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("no unused temporary file name"))
}

/// The caller removes the temp file on any `Err`.
fn write_and_swap(
    mut temp_file: File,
    temp: &Path,
    path: &Path,
    (target, template_file): (&Path, &TemplateFile),
    snapshot: &Snapshot,
    text: &str,
) -> Result<(), Abort> {
    // A rename gives the file to whoever created the temp; without `chown` the
    // only safe answer to a different owner is to not replace it.
    if owner_of(&temp_file.metadata()?) != snapshot.owner {
        return Err(Abort::Manual(ManualReason::OwnerMismatch));
    }
    temp_file.write_all(text.as_bytes())?;
    temp_file.sync_all()?;
    temp_file.set_permissions(snapshot.permissions.clone())?;
    drop(temp_file);

    // Last checks before the swap. `rename` cannot compare-and-swap, so the
    // remaining window is these few calls.
    check_no_symlinked_dirs(target, template_file)?;
    match fs::symlink_metadata(path) {
        Ok(now) if now.is_file() && Stamp::of(&now) == snapshot.stamp => {}
        Ok(_) => return Err(Abort::Manual(ManualReason::ChangedWhileRunning)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(Abort::Manual(ManualReason::ChangedWhileRunning));
        }
        Err(error) => return Err(Abort::Io(error)),
    }
    fs::rename(temp, path)?;
    Ok(())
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

    const FILES: &[TemplateFile] = &[
        TemplateFile {
            path: "CLAUDE.md",
            contents: "claude\n",
        },
        TemplateFile {
            path: "docs/agent-teams/README.md",
            contents: "docs\n",
        },
    ];

    fn outcomes(results: &[FileResult]) -> Vec<&'static str> {
        results
            .iter()
            .map(|r| match r.outcome {
                Outcome::Added => "added",
                Outcome::Skipped(_) => "skipped",
                Outcome::Failed(_) => "failed",
                Outcome::Appended
                | Outcome::Merged
                | Outcome::Unchanged
                | Outcome::Conflict(_)
                | Outcome::Manual(_) => "merge",
            })
            .collect()
    }

    #[test]
    fn fresh_target_adds_every_file_with_its_contents() {
        let dir = TempDir::new();
        let results = install_files(dir.path(), FILES, false).unwrap();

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
        let results = install_files(dir.path(), FILES, false).unwrap();

        let paths: Vec<&str> = results.iter().map(|r| r.path).collect();
        assert_eq!(paths, ["CLAUDE.md", "docs/agent-teams/README.md"]);
    }

    #[test]
    fn empty_template_adds_nothing() {
        let dir = TempDir::new();
        assert!(install_files(dir.path(), &[], false).unwrap().is_empty());
    }

    #[test]
    fn existing_file_is_skipped_and_left_unchanged() {
        let dir = TempDir::new();
        fs::write(dir.path().join("CLAUDE.md"), "mine").unwrap();

        let results = install_files(dir.path(), FILES, false).unwrap();

        assert_eq!(outcomes(&results), ["skipped", "added"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn running_twice_changes_nothing_the_second_time() {
        let dir = TempDir::new();
        install_files(dir.path(), FILES, false).unwrap();
        let results = install_files(dir.path(), FILES, false).unwrap();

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

        let error = install_files(&missing, FILES, false).unwrap_err();

        assert!(matches!(error, Error::TargetNotFound(_)));
        assert!(!missing.exists(), "the target must not be created");
    }

    #[test]
    fn target_that_is_a_file_is_an_error() {
        let dir = TempDir::new();
        let file = dir.path().join("file");
        fs::write(&file, "x").unwrap();

        let error = install_files(&file, FILES, false).unwrap_err();

        assert!(matches!(error, Error::TargetNotDirectory(_)));
    }

    #[test]
    fn a_failed_write_is_reported_and_the_others_continue() {
        let dir = TempDir::new();
        // A file named `docs` blocks creating `docs/agent-teams/`.
        fs::write(dir.path().join("docs"), "in the way").unwrap();

        let results = install_files(dir.path(), FILES, false).unwrap();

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

        let results = install_files(dir.path(), FILES, false).unwrap();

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

        let results = install_files(dir.path(), FILES, false).unwrap();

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

        let results = install_files(dir.path(), FILES, false).unwrap();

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

        let results = install_files(dir.path(), FILES, false).unwrap();

        assert_eq!(outcomes(&results), ["added", "added"]);
    }

    // ---- detection and merge ----

    const SETTINGS_PATH: &str = template::SETTINGS;

    /// A project with the real template installed, ready for merge tests.
    fn installed() -> TempDir {
        let dir = TempDir::new();
        install(dir.path(), false).unwrap();
        dir
    }

    fn outcome_of<'a>(results: &'a [FileResult], path: &str) -> &'a Outcome {
        &results.iter().find(|r| r.path == path).unwrap().outcome
    }

    fn read(dir: &TempDir, path: &str) -> String {
        fs::read_to_string(dir.path().join(path)).unwrap()
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn without_merge_existing_files_are_detected_never_modified() {
        let dir = TempDir::new();
        fs::write(dir.path().join("CLAUDE.md"), "# mine\n").unwrap();
        fs::create_dir(dir.path().join(".claude")).unwrap();
        fs::write(dir.path().join(SETTINGS_PATH), "{\"a\":1}").unwrap();

        let results = install(dir.path(), false).unwrap();

        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Skipped(Detection::Missing)
        ));
        assert!(matches!(
            outcome_of(&results, SETTINGS_PATH),
            Outcome::Skipped(Detection::Missing)
        ));
        assert_eq!(read(&dir, "CLAUDE.md"), "# mine\n");
        assert_eq!(read(&dir, SETTINGS_PATH), "{\"a\":1}");
    }

    #[test]
    fn freshly_installed_template_is_detected_as_present() {
        let dir = installed();
        let results = install(dir.path(), false).unwrap();

        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Skipped(Detection::Present)
        ));
        assert!(matches!(
            outcome_of(&results, SETTINGS_PATH),
            Outcome::Skipped(Detection::Present)
        ));
        assert!(matches!(
            outcome_of(&results, "docs/agent-teams/README.md"),
            Outcome::Skipped(Detection::Unknown)
        ));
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
            let dir = TempDir::new();
            fs::write(dir.path().join("CLAUDE.md"), existing).unwrap();

            let results = install(dir.path(), true).unwrap();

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
        let dir = TempDir::new();
        fs::write(dir.path().join("CLAUDE.md"), "# mine\n").unwrap();
        install(dir.path(), true).unwrap();
        let once = read(&dir, "CLAUDE.md");

        let results = install(dir.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Unchanged
        ));
        assert_eq!(read(&dir, "CLAUDE.md"), once);
    }

    #[test]
    fn merge_inserts_missing_settings_keys_and_keeps_order() {
        let dir = TempDir::new();
        fs::create_dir(dir.path().join(".claude")).unwrap();
        fs::write(dir.path().join(SETTINGS_PATH), "{\"zzz\": 1}").unwrap();

        let results = install(dir.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&results, SETTINGS_PATH),
            Outcome::Merged
        ));
        let text = read(&dir, SETTINGS_PATH);
        assert!(text.ends_with('\n'));
        assert!(text.find("zzz").unwrap() < text.find("teammateMode").unwrap());
        assert_eq!(
            entries(&dir.path().join(".claude")),
            ["settings.local.json"],
            "no temp file is left behind"
        );

        let again = install(dir.path(), true).unwrap();
        assert!(matches!(
            outcome_of(&again, SETTINGS_PATH),
            Outcome::Unchanged
        ));
        assert_eq!(read(&dir, SETTINGS_PATH), text);
    }

    #[test]
    fn conflicting_settings_are_reported_and_left_unchanged() {
        let dir = TempDir::new();
        fs::create_dir(dir.path().join(".claude")).unwrap();
        let mine = "{\"teammateMode\":\"in-process\"}";
        fs::write(dir.path().join(SETTINGS_PATH), mine).unwrap();

        let results = install(dir.path(), true).unwrap();

        let Outcome::Conflict(keys) = outcome_of(&results, SETTINGS_PATH) else {
            panic!("expected a conflict");
        };
        assert_eq!(keys, &["teammateMode"]);
        assert_eq!(read(&dir, SETTINGS_PATH), mine);
    }

    #[test]
    fn unsupported_settings_are_refused_without_leaking_content() {
        let dir = TempDir::new();
        fs::create_dir(dir.path().join(".claude")).unwrap();
        let mine = "{\"sentinel-secret\": // comment\n 1}";
        fs::write(dir.path().join(SETTINGS_PATH), mine).unwrap();

        let results = install(dir.path(), true).unwrap();

        let outcome = outcome_of(&results, SETTINGS_PATH);
        assert!(matches!(
            outcome,
            Outcome::Manual(ManualReason::Unsupported(_))
        ));
        assert!(!format!("{outcome:?}").contains("sentinel-secret"));
        if let Outcome::Manual(reason) = outcome {
            assert!(!reason.to_string().contains("sentinel-secret"));
        }
        assert_eq!(read(&dir, SETTINGS_PATH), mine);
    }

    #[test]
    fn oversized_and_non_utf8_files_are_refused() {
        let dir = TempDir::new();
        fs::write(dir.path().join("CLAUDE.md"), vec![b'a'; 1024 * 1024 + 1]).unwrap();
        fs::create_dir(dir.path().join(".claude")).unwrap();
        fs::write(dir.path().join(SETTINGS_PATH), [0xff, 0xfe, b'{']).unwrap();

        let merged = install(dir.path(), true).unwrap();
        let plain = install(dir.path(), false).unwrap();

        assert!(matches!(
            outcome_of(&merged, "CLAUDE.md"),
            Outcome::Manual(ManualReason::TooLarge)
        ));
        assert!(matches!(
            outcome_of(&merged, SETTINGS_PATH),
            Outcome::Manual(ManualReason::NotUtf8)
        ));
        assert!(matches!(
            outcome_of(&plain, "CLAUDE.md"),
            Outcome::Skipped(Detection::Unknown)
        ));
    }

    #[test]
    fn a_file_of_exactly_one_mib_is_read() {
        let dir = TempDir::new();
        fs::write(dir.path().join("CLAUDE.md"), vec![b'a'; 1024 * 1024]).unwrap();

        let results = install(dir.path(), false).unwrap();

        assert!(matches!(
            outcome_of(&results, "CLAUDE.md"),
            Outcome::Skipped(Detection::Missing)
        ));
    }

    #[test]
    fn a_stale_snapshot_is_never_written_over_a_changed_file() {
        let dir = TempDir::new();
        fs::create_dir(dir.path().join(".claude")).unwrap();
        let path = dir.path().join(SETTINGS_PATH);
        fs::write(&path, "{\"a\":1}").unwrap();
        let snapshot = read_bounded(&path).unwrap();
        fs::write(&path, "{\"a\":1,\"b\":2}").unwrap();
        let file = &template::FILES[1];

        let outcome = replace_settings(dir.path(), file, &path, &snapshot, "{\"x\":1}\n");

        assert!(matches!(
            outcome,
            Outcome::Manual(ManualReason::ChangedWhileRunning)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"a\":1,\"b\":2}");
        assert_eq!(
            entries(&dir.path().join(".claude")),
            ["settings.local.json"]
        );
    }

    #[test]
    fn a_stale_snapshot_is_never_appended_to_a_changed_file() {
        let dir = TempDir::new();
        let path = dir.path().join("CLAUDE.md");
        fs::write(&path, "# mine").unwrap();
        let snapshot = read_bounded(&path).unwrap();
        fs::write(&path, "# mine, edited meanwhile").unwrap();

        let outcome = append_section(&path, &snapshot);

        assert!(matches!(
            outcome,
            Outcome::Manual(ManualReason::ChangedWhileRunning)
        ));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# mine, edited meanwhile"
        );
    }

    #[test]
    fn a_file_that_vanished_is_not_recreated_by_append() {
        let dir = TempDir::new();
        let path = dir.path().join("CLAUDE.md");
        fs::write(&path, "# mine").unwrap();
        let snapshot = read_bounded(&path).unwrap();
        fs::remove_file(&path).unwrap();

        let outcome = append_section(&path, &snapshot);

        assert!(matches!(
            outcome,
            Outcome::Manual(ManualReason::ChangedWhileRunning)
        ));
        assert!(!path.exists());
    }

    #[test]
    fn an_existing_temp_name_is_skipped_and_left_alone() {
        let dir = TempDir::new();
        fs::create_dir(dir.path().join(".claude")).unwrap();
        let path = dir.path().join(SETTINGS_PATH);
        fs::write(&path, "{}").unwrap();
        let stale = temp_path(&path, 0);
        fs::write(&stale, "stale").unwrap();

        let results = install(dir.path(), true).unwrap();

        assert!(matches!(
            outcome_of(&results, SETTINGS_PATH),
            Outcome::Merged
        ));
        assert_eq!(fs::read_to_string(&stale).unwrap(), "stale");
        assert_eq!(entries(&dir.path().join(".claude")).len(), 2);
    }

    #[test]
    fn display_of_every_reason_is_fixed_text() {
        assert_eq!(ManualReason::Symlink.to_string(), "symlink");
        assert_eq!(ManualReason::TooLarge.to_string(), "larger than 1 MiB");
        assert_eq!(ManualReason::ReadOnly.to_string(), "read-only");
        assert_eq!(
            ManualReason::ChangedWhileRunning.to_string(),
            "changed while maestro was running"
        );
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::os::unix::fs::{PermissionsExt, symlink};

        fn mode(path: &Path) -> u32 {
            fs::metadata(path).unwrap().permissions().mode() & 0o7777
        }

        fn is_privileged(dir: &Path) -> bool {
            let probe = dir.join("probe-privileged");
            fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
            let privileged = fs::write(&probe, "").is_ok();
            if privileged {
                fs::remove_file(&probe).unwrap();
            }
            fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
            privileged
        }

        #[test]
        fn merge_preserves_the_file_mode() {
            let dir = TempDir::new();
            fs::create_dir(dir.path().join(".claude")).unwrap();
            let path = dir.path().join(SETTINGS_PATH);
            fs::write(&path, "{}").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

            install(dir.path(), true).unwrap();

            assert_eq!(mode(&path), 0o600);
            assert!(read(&dir, SETTINGS_PATH).contains("teammateMode"));
        }

        #[test]
        fn merge_preserves_a_wider_mode_too() {
            let dir = TempDir::new();
            fs::create_dir(dir.path().join(".claude")).unwrap();
            let path = dir.path().join(SETTINGS_PATH);
            fs::write(&path, "{}").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();

            install(dir.path(), true).unwrap();

            assert_eq!(mode(&path), 0o664);
        }

        #[test]
        fn symlinked_files_are_refused_and_not_followed() {
            let dir = TempDir::new();
            let outside = TempDir::new();
            fs::create_dir(dir.path().join(".claude")).unwrap();
            let claude = outside.path().join("claude");
            let settings = outside.path().join("settings");
            fs::write(&claude, "# theirs").unwrap();
            fs::write(&settings, "{}").unwrap();
            symlink(&claude, dir.path().join("CLAUDE.md")).unwrap();
            symlink(&settings, dir.path().join(SETTINGS_PATH)).unwrap();

            let results = install(dir.path(), true).unwrap();

            for path in ["CLAUDE.md", SETTINGS_PATH] {
                assert!(
                    matches!(
                        outcome_of(&results, path),
                        Outcome::Manual(ManualReason::Symlink)
                    ),
                    "{path}"
                );
            }
            assert_eq!(fs::read_to_string(&claude).unwrap(), "# theirs");
            assert_eq!(fs::read_to_string(&settings).unwrap(), "{}");
        }

        #[test]
        fn a_symlinked_claude_directory_is_never_read_or_written() {
            let dir = TempDir::new();
            let outside = TempDir::new();
            fs::write(outside.path().join("settings.local.json"), "{}").unwrap();
            symlink(outside.path(), dir.path().join(".claude")).unwrap();

            let results = install(dir.path(), true).unwrap();

            assert!(matches!(
                outcome_of(&results, SETTINGS_PATH),
                Outcome::Failed(_)
            ));
            assert_eq!(
                fs::read_to_string(outside.path().join("settings.local.json")).unwrap(),
                "{}"
            );
            assert_eq!(entries(outside.path()), ["settings.local.json"]);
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

            let merged = install(dir.path(), true).unwrap();
            let plain = install(dir.path(), false).unwrap();

            assert!(matches!(
                outcome_of(&merged, "CLAUDE.md"),
                Outcome::Manual(ManualReason::NotRegularFile)
            ));
            assert!(matches!(
                outcome_of(&plain, "CLAUDE.md"),
                Outcome::Skipped(Detection::Unknown)
            ));
        }

        #[test]
        fn a_hard_linked_settings_file_is_refused() {
            let dir = TempDir::new();
            fs::create_dir(dir.path().join(".claude")).unwrap();
            let path = dir.path().join(SETTINGS_PATH);
            fs::write(&path, "{}").unwrap();
            let link = dir.path().join("other-name");
            fs::hard_link(&path, &link).unwrap();

            let results = install(dir.path(), true).unwrap();

            assert!(matches!(
                outcome_of(&results, SETTINGS_PATH),
                Outcome::Manual(ManualReason::HardLinked)
            ));
            assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
            assert_eq!(fs::read_to_string(&link).unwrap(), "{}");
        }

        #[test]
        fn a_hard_linked_claude_md_is_appended_in_place() {
            let dir = TempDir::new();
            let path = dir.path().join("CLAUDE.md");
            fs::write(&path, "# mine\n").unwrap();
            let link = dir.path().join("other-name");
            fs::hard_link(&path, &link).unwrap();

            let results = install(dir.path(), true).unwrap();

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
        fn read_only_files_are_refused_even_for_privileged_users() {
            let dir = TempDir::new();
            fs::create_dir(dir.path().join(".claude")).unwrap();
            let claude = dir.path().join("CLAUDE.md");
            let settings = dir.path().join(SETTINGS_PATH);
            fs::write(&claude, "# mine\n").unwrap();
            fs::write(&settings, "{}").unwrap();
            for path in [&claude, &settings] {
                fs::set_permissions(path, fs::Permissions::from_mode(0o444)).unwrap();
            }

            let results = install(dir.path(), true).unwrap();

            for path in ["CLAUDE.md", SETTINGS_PATH] {
                assert!(
                    matches!(
                        outcome_of(&results, path),
                        Outcome::Manual(ManualReason::ReadOnly)
                    ),
                    "{path}"
                );
            }
            assert_eq!(fs::read_to_string(&claude).unwrap(), "# mine\n");
            assert_eq!(fs::read_to_string(&settings).unwrap(), "{}");
            assert_eq!(
                entries(&dir.path().join(".claude")),
                ["settings.local.json"]
            );
        }

        #[test]
        fn a_read_only_directory_fails_the_merge_and_leaves_the_file_and_no_temp() {
            let dir = TempDir::new();
            fs::create_dir(dir.path().join(".claude")).unwrap();
            let path = dir.path().join(SETTINGS_PATH);
            fs::write(&path, "{}").unwrap();
            let claude_dir = dir.path().join(".claude");
            if is_privileged(&claude_dir) {
                eprintln!("skipped: permission checks do not apply to this user");
                return;
            }
            fs::set_permissions(&claude_dir, fs::Permissions::from_mode(0o555)).unwrap();

            let results = install(dir.path(), true).unwrap();

            fs::set_permissions(&claude_dir, fs::Permissions::from_mode(0o755)).unwrap();
            let Outcome::Failed(error) = outcome_of(&results, SETTINGS_PATH) else {
                panic!("expected a failure");
            };
            assert!(error.to_string().contains("settings.local.json"), "{error}");
            assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
            assert_eq!(entries(&claude_dir), ["settings.local.json"]);
        }

        #[test]
        fn a_target_swapped_for_a_directory_aborts_and_removes_the_temp() {
            let dir = TempDir::new();
            fs::create_dir(dir.path().join(".claude")).unwrap();
            let path = dir.path().join(SETTINGS_PATH);
            fs::write(&path, "{}").unwrap();
            let snapshot = read_bounded(&path).unwrap();
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            let file = &template::FILES[1];

            let outcome = replace_settings(dir.path(), file, &path, &snapshot, "{\"x\":1}\n");

            assert!(matches!(
                outcome,
                Outcome::Manual(ManualReason::ChangedWhileRunning)
            ));
            assert_eq!(
                entries(&dir.path().join(".claude")),
                ["settings.local.json"]
            );
        }
    }
}
