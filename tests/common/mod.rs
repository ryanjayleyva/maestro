//! Helpers shared by the integration tests. Each test crate uses a different
//! subset, so unused items are expected.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub const CLAUDE_MD: &str = "CLAUDE.md";
pub const SETTINGS: &str = ".claude/settings.local.json";
pub const README: &str = "docs/agent-teams/README.md";

/// Every file `add claude-tmux` installs, in install order.
pub const FILES: [&str; 3] = [CLAUDE_MD, SETTINGS, README];

/// A claude-tmux template file, read from the source tree.
pub fn template_file(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("templates/claude-tmux")
        .join(relative);
    fs::read_to_string(path).unwrap()
}

/// The exact section heading, read from the template so tests never copy it.
pub fn heading() -> String {
    template_file(CLAUDE_MD)
        .lines()
        .find(|line| line.starts_with("## "))
        .expect("template has a section heading")
        .to_owned()
}

/// A unique empty directory under the system temp dir, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        // Tests in one binary run in parallel, so the pid alone is not unique.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "maestro-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    /// Writes `bytes` at `rel`, creating parent directories.
    pub fn seed(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Tests chmod things read-only; make the tree removable again.
        #[cfg(unix)]
        restore_permissions(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn restore_permissions(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => restore_permissions(&path),
            Ok(meta) if meta.is_file() => {
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o644));
            }
            _ => {}
        }
    }
}
