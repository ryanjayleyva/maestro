//! Writes the template's files into a project without overwriting anything.
//!
//! This is the only module that writes into the user's project.

use crate::error::Error;
use crate::template::{self, TemplateFile};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum Outcome {
    Added,
    Skipped,
    Failed(io::Error),
}

#[derive(Debug)]
pub struct FileResult {
    pub path: &'static str,
    pub outcome: Outcome,
}

/// A file that cannot be written is reported as `Failed` and does not stop the others.
pub fn install(target: &Path) -> Result<Vec<FileResult>, Error> {
    install_files(target, template::FILES)
}

fn install_files(target: &Path, files: &[TemplateFile]) -> Result<Vec<FileResult>, Error> {
    check_target(target)?;
    Ok(files
        .iter()
        .map(|file| FileResult {
            path: file.path,
            outcome: write_new(target, file),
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

fn write_new(target: &Path, file: &TemplateFile) -> Outcome {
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
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Outcome::Skipped,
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
                Outcome::Skipped => "skipped",
                Outcome::Failed(_) => "failed",
            })
            .collect()
    }

    #[test]
    fn fresh_target_adds_every_file_with_its_contents() {
        let dir = TempDir::new();
        let results = install_files(dir.path(), FILES).unwrap();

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
        let results = install_files(dir.path(), FILES).unwrap();

        let paths: Vec<&str> = results.iter().map(|r| r.path).collect();
        assert_eq!(paths, ["CLAUDE.md", "docs/agent-teams/README.md"]);
    }

    #[test]
    fn empty_template_adds_nothing() {
        let dir = TempDir::new();
        assert!(install_files(dir.path(), &[]).unwrap().is_empty());
    }

    #[test]
    fn existing_file_is_skipped_and_left_unchanged() {
        let dir = TempDir::new();
        fs::write(dir.path().join("CLAUDE.md"), "mine").unwrap();

        let results = install_files(dir.path(), FILES).unwrap();

        assert_eq!(outcomes(&results), ["skipped", "added"]);
        assert_eq!(
            fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(),
            "mine"
        );
    }

    #[test]
    fn running_twice_changes_nothing_the_second_time() {
        let dir = TempDir::new();
        install_files(dir.path(), FILES).unwrap();
        let results = install_files(dir.path(), FILES).unwrap();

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

        let error = install_files(&missing, FILES).unwrap_err();

        assert!(matches!(error, Error::TargetNotFound(_)));
        assert!(!missing.exists(), "the target must not be created");
    }

    #[test]
    fn target_that_is_a_file_is_an_error() {
        let dir = TempDir::new();
        let file = dir.path().join("file");
        fs::write(&file, "x").unwrap();

        let error = install_files(&file, FILES).unwrap_err();

        assert!(matches!(error, Error::TargetNotDirectory(_)));
    }

    #[test]
    fn a_failed_write_is_reported_and_the_others_continue() {
        let dir = TempDir::new();
        // A file named `docs` blocks creating `docs/agent-teams/`.
        fs::write(dir.path().join("docs"), "in the way").unwrap();

        let results = install_files(dir.path(), FILES).unwrap();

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

        let results = install_files(dir.path(), FILES).unwrap();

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

        let results = install_files(dir.path(), FILES).unwrap();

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

        let results = install_files(dir.path(), FILES).unwrap();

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

        let results = install_files(dir.path(), FILES).unwrap();

        assert_eq!(outcomes(&results), ["added", "added"]);
    }
}
