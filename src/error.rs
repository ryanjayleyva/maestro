//! The errors maestro reports to the user.

use std::error;
use std::fmt;
use std::io;
use std::path::PathBuf;

#[derive(Debug)]
pub enum Error {
    Usage(String),
    TargetNotFound(PathBuf),
    TargetNotDirectory(PathBuf),
    Io { path: PathBuf, source: io::Error },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(message) => f.write_str(message),
            Error::TargetNotFound(path) => {
                write!(f, "target directory not found: {}", path.display())
            }
            Error::TargetNotDirectory(path) => {
                write!(f, "target is not a directory: {}", path.display())
            }
            Error::Io { path, source } => write!(f, "cannot access {}: {source}", path.display()),
        }
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            Error::Usage(_) | Error::TargetNotFound(_) | Error::TargetNotDirectory(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;
    use std::path::Path;

    #[test]
    fn display_names_the_path() {
        let path = Path::new("/some/project");
        let errors = [
            Error::TargetNotFound(path.to_path_buf()),
            Error::TargetNotDirectory(path.to_path_buf()),
            Error::Io {
                path: path.to_path_buf(),
                source: io::Error::from(io::ErrorKind::PermissionDenied),
            },
        ];
        for error in errors {
            assert!(
                error.to_string().contains("/some/project"),
                "missing path in: {error}"
            );
        }
    }

    #[test]
    fn usage_displays_its_message() {
        let error = Error::Usage("unknown command: x".to_string());
        assert_eq!(error.to_string(), "unknown command: x");
        assert!(error.source().is_none());
    }

    #[test]
    fn io_error_exposes_its_source() {
        let error = Error::Io {
            path: PathBuf::from("x"),
            source: io::Error::from(io::ErrorKind::PermissionDenied),
        };
        assert!(error.source().is_some());
        assert!(Error::TargetNotFound(PathBuf::from("x")).source().is_none());
    }
}
