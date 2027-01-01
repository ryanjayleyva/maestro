//! Writes the template's files into a project without overwriting anything.
//!
//! This is the only module that writes into the user's project.

use crate::error::Error;
use crate::template::{self, TemplateFile};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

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

fn write_new(target: &Path, file: &TemplateFile) -> Outcome {
    let destination = target.join(file.path);

    // An existing file implies its parent exists, so this never creates
    // directories for a file that will be skipped.
    if let Some(parent) = destination.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        return Outcome::Failed(error);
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
            let _ = fs::remove_file(&destination);
            Outcome::Failed(error)
        }
    }
}
