//! Adversarial tests for `maestro add claude-tmux [--merge]`.
//!
//! These run the real binary against hostile project directories (symlinks,
//! FIFOs, huge files, hard links, read-only files, odd Markdown) and check the
//! safety promises: existing bytes are never lost, an existing settings file is
//! never touched, nothing is written through a symlink, no temp files are left
//! behind, a second run changes nothing, and file contents never reach stdout
//! or stderr.
//!
//! Every test works in its own temp directory, removed on drop. Anything that
//! could hang runs under a watchdog.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const CLAUDE_MD: &str = "CLAUDE.md";
const SETTINGS: &str = ".claude/settings.local.json";
const README: &str = "docs/agent-teams/README.md";
use std::time::{Duration, Instant, SystemTime};

const SENTINEL: &str = "SENTINEL_d41d8cd9_do_not_print";
const WATCHDOG: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------- harness

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "maestro-adv-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        TempDir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn join(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    /// Writes `bytes` at `rel`, creating parent directories.
    fn seed(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let path = self.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Tests chmod things read-only; make the tree removable again.
        restore_permissions(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn restore_permissions(dir: &Path) {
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

struct Run {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Run {
    fn out(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    fn err(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    fn both(&self) -> String {
        format!("{}{}", self.out(), self.err())
    }

    /// True when some stdout line starts with `prefix`.
    fn has_line(&self, prefix: &str) -> bool {
        self.out().lines().any(|line| line.starts_with(prefix))
    }
}

/// Runs the binary under a watchdog: a hang (for instance a read of a FIFO)
/// fails the test instead of blocking the suite.
fn run_in(cwd: Option<&Path>, args: &[&str], envs: &[(&str, &str)]) -> Run {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let tag = format!(
        "maestro-adv-out-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let out_path = std::env::temp_dir().join(format!("{tag}.out"));
    let err_path = std::env::temp_dir().join(format!("{tag}.err"));

    let mut command = Command::new(env!("CARGO_BIN_EXE_maestro"));
    command
        .args(args)
        .env_remove("NO_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .stdin(Stdio::null())
        .stdout(File::create(&out_path).unwrap())
        .stderr(File::create(&err_path).unwrap());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = command.spawn().unwrap();

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > WATCHDOG {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&out_path);
            let _ = fs::remove_file(&err_path);
            panic!("HANG: maestro {args:?} did not finish in {WATCHDOG:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };

    let run = Run {
        code: status.code(),
        stdout: fs::read(&out_path).unwrap(),
        stderr: fs::read(&err_path).unwrap(),
    };
    let _ = fs::remove_file(&out_path);
    let _ = fs::remove_file(&err_path);
    run
}

fn run(args: &[&str]) -> Run {
    run_in(None, args, &[])
}

/// `maestro add claude-tmux --dir D [--merge] --color never`.
fn add(dir: &Path, merge: bool) -> Run {
    let mut args = vec!["add", "claude-tmux", "--dir", dir.to_str().unwrap()];
    if merge {
        args.push("--merge");
    }
    args.extend(["--color", "never"]);
    run(&args)
}

/// Every entry under `root` without following symlinks: kind plus bytes (or link target).
fn snapshot(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, into: &mut BTreeMap<String, String>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let rel = path.strip_prefix(root).unwrap().display().to_string();
            let meta = fs::symlink_metadata(&path).unwrap();
            let kind = if meta.file_type().is_symlink() {
                format!("symlink -> {}", fs::read_link(&path).unwrap().display())
            } else if meta.is_dir() {
                walk(root, &path, into);
                "dir".to_string()
            } else if meta.is_file() {
                format!("file {:?}", fs::read(&path).unwrap())
            } else {
                "special".to_string()
            };
            into.insert(rel, kind);
        }
    }
    let mut map = BTreeMap::new();
    walk(root, root, &mut map);
    map
}

/// Directory entries (names only) of `dir`, to spot leftover temp files.
fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    all.sort();
    all
}

fn assert_no_temp_leftovers(dir: &TempDir) {
    for folder in [dir.path().to_path_buf(), dir.join(".claude")] {
        if !folder.is_dir() {
            continue;
        }
        for name in names(&folder) {
            assert!(
                !name.contains(".tmp") && !name.contains("maestro-"),
                "leftover temp file {name:?} in {}",
                folder.display()
            );
        }
    }
}

fn assert_no_leak(run: &Run, needles: &[&str]) {
    let all = run.both();
    for needle in needles {
        assert!(
            !all.contains(needle),
            "file content leaked into output: {needle:?}\n---\n{all}"
        );
    }
}

/// The template's section heading, read from the template source of truth.
fn heading() -> String {
    let template = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/claude-tmux/CLAUDE.md"),
    )
    .unwrap();
    template
        .lines()
        .find(|line| line.starts_with("## "))
        .expect("template has a section heading")
        .to_string()
}

fn is_root() -> bool {
    Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
        .unwrap_or(false)
}

/// Old mtime so that any rewrite, even of identical bytes, is visible.
fn age(path: &Path) {
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    File::open(path).unwrap().set_modified(long_ago).unwrap();
}

/// (mtime ns, ctime ns, inode) of a file, without following symlinks.
fn stamp(path: &Path) -> (i64, i64, u64) {
    let meta = fs::symlink_metadata(path).unwrap();
    (
        meta.mtime() * 1_000_000_000 + meta.mtime_nsec(),
        meta.ctime() * 1_000_000_000 + meta.ctime_nsec(),
        meta.ino(),
    )
}

fn count(haystack: &[u8], needle: &str) -> usize {
    String::from_utf8_lossy(haystack).matches(needle).count()
}

fn is_merged_or_appended_line(run: &Run) -> bool {
    run.has_line("merged:") || run.has_line("appended:")
}

// -------------------------------------------------- filesystem hazards

#[test]
fn read_only_files_are_left_alone() {
    if is_root() {
        return; // root ignores permission bits; the tool must still refuse, but we cannot set up a difference
    }
    let dir = TempDir::new();
    let settings = dir.seed(SETTINGS, br#"{"keep":1}"#);
    let claude = dir.seed(CLAUDE_MD, b"# mine\n");
    for path in [&settings, &claude] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o444)).unwrap();
    }
    let before = (fs::read(&settings).unwrap(), fs::read(&claude).unwrap());

    let result = add(dir.path(), true);

    assert_eq!(result.code, Some(0), "{}", result.both());
    assert_eq!(
        (fs::read(&settings).unwrap(), fs::read(&claude).unwrap()),
        before
    );
    for path in [&settings, &claude] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o444,
            "read-only protection was lost"
        );
    }
    assert!(!is_merged_or_appended_line(&result), "{}", result.out());
    assert_no_temp_leftovers(&dir);
}

#[test]
fn read_only_claude_dir_with_existing_settings_is_skipped_cleanly() {
    if is_root() {
        return;
    }
    let dir = TempDir::new();
    let settings = dir.seed(SETTINGS, format!("{{\"keep\":\"{SENTINEL}\"}}").as_bytes());
    fs::set_permissions(dir.join(".claude"), fs::Permissions::from_mode(0o555)).unwrap();

    let result = add(dir.path(), true);

    assert_eq!(result.code, Some(0), "{}", result.both());
    assert!(
        result.has_line("skipped (exists): .claude/settings"),
        "{}",
        result.out()
    );
    assert_eq!(
        fs::read(&settings).unwrap(),
        format!("{{\"keep\":\"{SENTINEL}\"}}").as_bytes()
    );
    assert_eq!(names(&dir.join(".claude")), ["settings.local.json"]);
    assert_no_leak(&result, &[SENTINEL]);
    assert!(!result.has_line("merged:"), "{}", result.out());
}

/// plain, `--merge`, and the rich style each with and without `--merge`.
fn add_in_every_mode(dir: &Path) -> Vec<Run> {
    let d = dir.to_str().unwrap();
    [
        vec!["add", "claude-tmux", "--dir", d, "--color", "never"],
        vec![
            "add",
            "claude-tmux",
            "--dir",
            d,
            "--color",
            "never",
            "--merge",
        ],
        vec!["add", "claude-tmux", "--dir", d, "--color", "always"],
        vec![
            "add",
            "claude-tmux",
            "--dir",
            d,
            "--color",
            "always",
            "--merge",
        ],
    ]
    .iter()
    .map(|args| run(args))
    .collect()
}

#[test]
fn existing_settings_are_never_modified_in_any_mode() {
    let mut invalid_utf8 = format!("{{\"k\":\"{SENTINEL}\"}}").into_bytes();
    invalid_utf8.extend_from_slice(&[0xFF, 0xFE]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("template keys", format!("{{\"teammateMode\":\"tmux\",\"env\":{{\"CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS\":\"1\",\"K\":\"{SENTINEL}\"}}}}").into_bytes()),
        ("conflicting value", format!("{{\"teammateMode\":\"{SENTINEL}\"}}").into_bytes()),
        ("comments and duplicates", format!("// {SENTINEL}\n{{\"a\":1,\"a\":2,}}").into_bytes()),
        ("invalid utf-8", invalid_utf8),
        ("nul", b"{\"a\":1}\0".to_vec()),
    ];
    for (name, bytes) in cases {
        let dir = TempDir::new();
        let path = dir.seed(SETTINGS, &bytes);
        age(&path);
        let before = stamp(&path);

        for result in add_in_every_mode(dir.path()) {
            assert_eq!(result.code, Some(0), "{name}: {}", result.both());
            assert!(
                result.out().contains("skipped (exists): .claude/settings"),
                "{name}: {}",
                result.out()
            );
            assert!(
                !result.out().contains("merged:") && !result.out().contains("conflict:"),
                "{name}"
            );
            assert_no_leak(&result, &[SENTINEL]);
            assert_eq!(fs::read(&path).unwrap(), bytes, "{name}: bytes changed");
            assert_eq!(stamp(&path), before, "{name}: file was touched");
        }
        assert_no_temp_leftovers(&dir);
    }
}

#[test]
fn hard_linked_settings_keep_their_link_and_bytes() {
    let dir = TempDir::new();
    let original = br#"{"keep":1}"#;
    let path = dir.seed(SETTINGS, original);
    let other = dir.join("elsewhere.json");
    fs::hard_link(&path, &other).unwrap();

    for result in add_in_every_mode(dir.path()) {
        assert_eq!(result.code, Some(0), "{}", result.both());
    }

    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(fs::metadata(&path).unwrap().nlink(), 2, "link was broken");
}

#[test]
fn merge_append_preserves_claude_md_mode_and_prefix() {
    for mode in [0o600, 0o640, 0o664, 0o644] {
        let dir = TempDir::new();
        let original = b"# mine\nkeep\n";
        let path = dir.seed(CLAUDE_MD, original);
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();

        let result = add(dir.path(), true);

        assert_eq!(result.code, Some(0), "{}", result.both());
        assert!(result.has_line("appended:"), "{}", result.out());
        assert!(fs::read(&path).unwrap().starts_with(original));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            mode
        );
        assert_no_temp_leftovers(&dir);
    }
}

#[test]
fn symlinked_and_dangling_settings_are_skipped_and_never_created_through() {
    let outside = TempDir::new();
    let live = outside.seed("live.json", format!("{{\"k\":\"{SENTINEL}\"}}").as_bytes());
    let dangling = outside.join("new.json");
    for (name, target) in [("live", &live), ("dangling", &dangling)] {
        let dir = TempDir::new();
        fs::create_dir(dir.join(".claude")).unwrap();
        symlink(target, dir.join(SETTINGS)).unwrap();
        let before = snapshot(outside.path());

        for result in add_in_every_mode(dir.path()) {
            assert_eq!(result.code, Some(0), "{name}: {}", result.both());
            assert!(
                result
                    .out()
                    .contains("skipped (exists): .claude/settings.local.json"),
                "{name}: {}",
                result.out()
            );
            assert_no_leak(&result, &[SENTINEL]);
        }
        assert_eq!(snapshot(outside.path()), before, "{name}");
        assert!(
            fs::symlink_metadata(dir.join(SETTINGS))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
    assert!(!dangling.exists(), "created through a dangling symlink");
}

#[test]
fn hard_linked_claude_md_is_appended_in_place() {
    let dir = TempDir::new();
    let path = dir.seed(CLAUDE_MD, b"# shared\n");
    let other = dir.join("shared.md");
    fs::hard_link(&path, &other).unwrap();

    let result = add(dir.path(), true);

    assert_eq!(result.code, Some(0), "{}", result.both());
    assert_eq!(fs::read(&path).unwrap(), fs::read(&other).unwrap());
    assert_eq!(fs::metadata(&path).unwrap().nlink(), 2);
    assert!(fs::read(&path).unwrap().starts_with(b"# shared\n"));
}

#[test]
fn symlinks_are_never_followed() {
    // Files outside the project that must never be read into output or written.
    let outside = TempDir::new();
    let target = TempDir::new();

    let victim_settings = outside.seed(
        "victim.json",
        format!("{{\"k\":\"{SENTINEL}\"}}").as_bytes(),
    );
    let victim_md = outside.seed("victim.md", format!("# {SENTINEL}\n").as_bytes());
    symlink(&victim_md, target.join(CLAUDE_MD)).unwrap();
    fs::create_dir(target.join(".claude")).unwrap();
    symlink(&victim_settings, target.join(SETTINGS)).unwrap();
    let outside_before = snapshot(outside.path());

    for merge in [false, true] {
        let result = add(target.path(), merge);
        assert!(result.code.is_some(), "killed by a signal");
        assert_eq!(snapshot(outside.path()), outside_before, "merge={merge}");
        assert!(
            fs::symlink_metadata(target.join(CLAUDE_MD))
                .unwrap()
                .file_type()
                .is_symlink(),
            "CLAUDE.md symlink was replaced"
        );
        assert!(
            fs::symlink_metadata(target.join(SETTINGS))
                .unwrap()
                .file_type()
                .is_symlink(),
            "settings symlink was replaced"
        );
        assert!(!is_merged_or_appended_line(&result), "{}", result.out());
        assert_no_leak(&result, &[SENTINEL]);
        assert_no_temp_leftovers(&target);
    }
}

#[test]
fn symlinked_claude_directory_is_never_read_or_written_through() {
    let outside = TempDir::new();
    outside.seed(
        "settings.local.json",
        format!("{{\"k\":\"{SENTINEL}\"}}").as_bytes(),
    );
    let target = TempDir::new();
    symlink(outside.path(), target.join(".claude")).unwrap();
    let before = snapshot(outside.path());

    for merge in [false, true] {
        let result = add(target.path(), merge);
        assert!(result.code.is_some());
        assert_eq!(snapshot(outside.path()), before, "merge={merge}");
        assert_no_leak(&result, &[SENTINEL]);
        assert!(!result.has_line("merged:"), "{}", result.out());
    }
}

#[test]
fn dangling_symlinks_are_not_created_through() {
    let outside = TempDir::new();
    let target = TempDir::new();
    let md_victim = outside.join("new.md");
    let json_victim = outside.join("new.json");
    symlink(&md_victim, target.join(CLAUDE_MD)).unwrap();
    fs::create_dir(target.join(".claude")).unwrap();
    symlink(&json_victim, target.join(SETTINGS)).unwrap();

    for merge in [false, true] {
        let result = add(target.path(), merge);
        assert!(result.code.is_some());
        assert!(
            !md_victim.exists() && !json_victim.exists(),
            "wrote through a dangling symlink"
        );
    }
}

fn mkfifo(path: &Path) {
    let status = Command::new("mkfifo").arg(path).status().unwrap();
    assert!(status.success());
}

#[test]
fn fifos_do_not_hang_and_are_not_replaced() {
    for victim in [CLAUDE_MD, SETTINGS] {
        for merge in [false, true] {
            let dir = TempDir::new();
            fs::create_dir_all(dir.join(".claude")).unwrap();
            mkfifo(&dir.join(victim));

            let result = add(dir.path(), merge); // the watchdog fails the test on a hang

            assert!(result.code.is_some());
            let meta = fs::symlink_metadata(dir.join(victim)).unwrap();
            assert!(
                !meta.is_file() && !meta.is_dir(),
                "{victim}: FIFO was replaced"
            );
            assert!(!is_merged_or_appended_line(&result), "{}", result.out());
        }
    }
}

#[test]
fn directories_in_place_of_files_are_left_alone() {
    let dir = TempDir::new();
    fs::create_dir_all(dir.join(CLAUDE_MD)).unwrap();
    fs::create_dir_all(dir.join(SETTINGS)).unwrap();
    for merge in [false, true] {
        let result = add(dir.path(), merge);
        assert!(result.code.is_some());
        assert!(dir.join(CLAUDE_MD).is_dir() && dir.join(SETTINGS).is_dir());
        assert!(!is_merged_or_appended_line(&result), "{}", result.out());
        assert_no_temp_leftovers(&dir);
    }
}

/// A file far bigger than the 1 MiB read limit, with the heading only at the very end.
#[test]
fn oversized_files_are_never_modified_and_never_fully_read() {
    let dir = TempDir::new();
    let md = dir.join(CLAUDE_MD);
    let json = dir.seed(SETTINGS, b"");
    {
        // Sparse: 3 GiB of zeros costs no disk, and reading it all would take long.
        let file = File::create(&md).unwrap();
        file.set_len(3 * 1024 * 1024 * 1024).unwrap();
        let mut tail = OpenOptions::new().write(true).open(&md).unwrap();
        std::io::Seek::seek(&mut tail, std::io::SeekFrom::End(0)).unwrap();
        writeln!(tail, "\n{}", heading()).unwrap();
        let file = File::create(&json).unwrap();
        file.set_len(2 * 1024 * 1024 + 1).unwrap();
    }
    let md_len = fs::metadata(&md).unwrap().len();
    let json_len = fs::metadata(&json).unwrap().len();

    for merge in [false, true] {
        let started = Instant::now();
        let result = add(dir.path(), merge);
        assert!(started.elapsed() < Duration::from_secs(15), "read too much");
        assert_eq!(result.code, Some(0), "{}", result.both());
        assert_eq!(
            fs::metadata(&md).unwrap().len(),
            md_len,
            "CLAUDE.md was modified"
        );
        assert_eq!(
            fs::metadata(&json).unwrap().len(),
            json_len,
            "settings was modified"
        );
        assert!(!is_merged_or_appended_line(&result), "{}", result.out());
    }
}

#[test]
fn files_just_over_the_limit_are_unknown_and_untouched() {
    let dir = TempDir::new();
    let mut body = vec![b'a'; 1024 * 1024 + 1];
    body.extend_from_slice(format!("\n{}\n", heading()).as_bytes());
    let md = dir.seed(CLAUDE_MD, &body);
    let result = add(dir.path(), true);
    assert_eq!(result.code, Some(0), "{}", result.both());
    assert_eq!(fs::read(&md).unwrap(), body);
    assert!(!result.has_line("appended:"), "{}", result.out());
}

// ----------------------------------------------------- CLAUDE.md shapes

fn claude_md_shapes() -> Vec<(&'static str, Vec<u8>)> {
    let h = heading();
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(b"# Mine\n");
    let mut bom_heading = vec![0xEF, 0xBB, 0xBF];
    bom_heading.extend_from_slice(format!("{h}\n").as_bytes());
    vec![
        ("empty", Vec::new()),
        ("no trailing newline", b"# Mine".to_vec()),
        ("one newline", b"# Mine\n".to_vec()),
        ("blank line end", b"# Mine\n\n".to_vec()),
        ("many blank lines", b"# Mine\n\n\n\n".to_vec()),
        ("crlf", b"# Mine\r\nbody\r\n".to_vec()),
        ("crlf no trailing newline", b"# Mine\r\nbody".to_vec()),
        ("lone CR end", b"# Mine\r".to_vec()),
        ("mixed endings", b"# Mine\r\nbody\nmore\r\n".to_vec()),
        ("bom", bom),
        ("bom with heading", bom_heading),
        ("whitespace only", b"   \n\t\n".to_vec()),
        ("NUL bytes", b"# Mine\0\0\n".to_vec()),
        ("unicode", "# Привет 🎼\n".as_bytes().to_vec()),
        (
            "heading as substring",
            format!("see {h} later\n").into_bytes(),
        ),
        ("heading with suffix", format!("{h} v2\n").into_bytes()),
        ("heading indented", format!("  {h}\n").into_bytes()),
        ("heading in fence", format!("```\n{h}\n```\n").into_bytes()),
        (
            "heading in tilde fence",
            format!("~~~\n{h}\n~~~\n").into_bytes(),
        ),
        (
            "unclosed fence",
            "```\ncode without end\n".as_bytes().to_vec(),
        ),
        ("unclosed tilde fence", "~~~\ncode\n".as_bytes().to_vec()),
        (
            "fence closed by shorter fence",
            format!("````\n{h}\n```\nstill code\n").into_bytes(),
        ),
        (
            "heading in html comment",
            format!("<!--\n{h}\n-->\n").into_bytes(),
        ),
        (
            "unclosed html comment",
            "<!-- never closed\n".as_bytes().to_vec(),
        ),
        ("heading exact", format!("{h}\nbody\n").into_bytes()),
        (
            "heading exact crlf",
            format!("{h}\r\nbody\r\n").into_bytes(),
        ),
        ("heading exact at eof", h.as_bytes().to_vec()),
        ("heading trailing spaces", format!("{h}   \n").into_bytes()),
    ]
}

#[test]
fn claude_md_shapes_are_append_only_and_idempotent() {
    let h = heading();
    for (name, original) in claude_md_shapes() {
        let dir = TempDir::new();
        let path = dir.seed(CLAUDE_MD, &original);
        age(&path);

        // Detection alone never writes.
        let before = stamp(&path);
        let plain = add(dir.path(), false);
        assert_eq!(plain.code, Some(0), "{name}: {}", plain.both());
        assert_eq!(
            fs::read(&path).unwrap(),
            original,
            "{name}: plain run wrote"
        );
        assert_eq!(stamp(&path), before, "{name}: plain run touched the file");

        // Merge: existing bytes are an untouched prefix.
        let first = add(dir.path(), true);
        assert_eq!(first.code, Some(0), "{name}: {}", first.both());
        let after_first = fs::read(&path).unwrap();
        assert!(
            after_first.starts_with(&original),
            "{name}: existing bytes were altered"
        );
        assert_eq!(
            first.has_line("appended:"),
            after_first.len() != original.len(),
            "{name}: output disagrees with the file\n{}",
            first.out()
        );
        // The heading appears at most once more than before.
        assert!(
            count(&after_first, &h) <= count(&original, &h) + 1,
            "{name}: duplicated the section"
        );

        // Second run: nothing changes, whatever the shape (unclosed fences included).
        age(&path);
        let stable = stamp(&path);
        let second = add(dir.path(), true);
        assert_eq!(second.code, Some(0), "{name}: {}", second.both());
        assert_eq!(
            fs::read(&path).unwrap(),
            after_first,
            "{name}: not idempotent"
        );
        assert_eq!(stamp(&path), stable, "{name}: second run rewrote the file");
        assert!(!second.has_line("appended:"), "{name}: appended twice");
        assert_no_temp_leftovers(&dir);
    }
}

#[test]
fn configured_claude_md_shapes_are_left_unchanged_under_merge() {
    let h = heading();
    for (name, bytes) in [
        ("exact", format!("# T\n\n{h}\nbody\n").into_bytes()),
        ("crlf", format!("# T\r\n\r\n{h}\r\nbody\r\n").into_bytes()),
        ("eof", format!("# T\n{h}").into_bytes()),
        ("trailing spaces", format!("{h}  \n").into_bytes()),
    ] {
        let dir = TempDir::new();
        let path = dir.seed(CLAUDE_MD, &bytes);
        let result = add(dir.path(), true);
        assert_eq!(result.code, Some(0), "{name}");
        assert_eq!(fs::read(&path).unwrap(), bytes, "{name}");
        assert!(!result.has_line("appended:"), "{name}");
    }
}

#[test]
fn appended_section_matches_print_output() {
    let dir = TempDir::new();
    let path = dir.seed(CLAUDE_MD, b"# Mine\n\nkeep\n");
    let result = add(dir.path(), true);
    assert_eq!(result.code, Some(0), "{}", result.both());
    let printed = run(&["print", "claude-tmux", "CLAUDE.md"]);
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.starts_with("# Mine\n\nkeep\n\n"),
        "blank-line separation: {text:?}"
    );
    assert!(
        text.contains(printed.out().trim_end()),
        "appended text differs from `maestro print claude-tmux CLAUDE.md`"
    );
}

#[test]
fn invalid_utf8_and_nul_claude_md_are_untouched_and_not_echoed() {
    let dir = TempDir::new();
    let mut bytes = format!("# {SENTINEL}\n").into_bytes();
    bytes.extend_from_slice(&[0xC3, 0x28, 0xFF, 0xFE, b'\n']);
    let path = dir.seed(CLAUDE_MD, &bytes);
    for merge in [false, true] {
        let result = add(dir.path(), merge);
        assert_eq!(result.code, Some(0), "{}", result.both());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_no_leak(&result, &[SENTINEL]);
    }
}

// ---------------------------------------------------- privacy / leakage

#[test]
fn no_file_content_reaches_any_output_in_any_mode() {
    let h = heading();
    for merge in [false, true] {
        for color in ["never", "always"] {
            let dir = TempDir::new();
            dir.seed(
                CLAUDE_MD,
                format!("# {SENTINEL}\nnot the heading {SENTINEL}\n").as_bytes(),
            );
            dir.seed(
                SETTINGS,
                format!("{{\"{SENTINEL}\":\"{SENTINEL}\",\"teammateMode\":\"{SENTINEL}\",\"env\":{{\"K\":\"{SENTINEL}\"}}}}")
                    .as_bytes(),
            );
            dir.seed(README, format!("{SENTINEL}\n{h}\n").as_bytes());
            let mut args = vec!["add", "claude-tmux", "--dir", dir.path().to_str().unwrap()];
            if merge {
                args.push("--merge");
            }
            args.extend(["--color", color]);
            let result = run(&args);
            assert_eq!(result.code, Some(0), "{}", result.both());
            assert_no_leak(&result, &[SENTINEL]);
        }
    }
}

// --------------------------------------------------- CLI / path hazards

#[test]
fn merge_flag_misuse_is_a_usage_error_and_touches_nothing() {
    let dir = TempDir::new();
    dir.seed(CLAUDE_MD, b"# Mine\n");
    dir.seed(SETTINGS, br#"{"keep":1}"#);
    let d = dir.path().to_str().unwrap().to_string();
    let before = snapshot(dir.path());

    let cases: Vec<Vec<&str>> = vec![
        vec!["doctor", "--merge"],
        vec!["doctor", "--dir", &d, "--merge"],
        vec!["print", "--merge", "claude-tmux", "CLAUDE.md"],
        vec!["print", "claude-tmux", "CLAUDE.md", "--merge"],
        vec!["add", "claude-tmux", "--dir", &d, "--merge", "--merge"],
        vec!["add", "claude-tmux", "--dir", &d, "--merge=1"],
        vec!["add", "claude-tmux", "--dir", &d, "--merg"],
        vec!["add", "claude-tmux", "--dir", &d, "--MERGE"],
        vec!["add", "claude-tmux", "--dir", &d, "--color", "--merge"],
        vec!["add", "claude-tmux", "--dir", &d, "--merge", "--dir"],
        vec!["add", "--merge", "--dir", &d],
    ];
    for args in cases {
        let result = run(&args);
        assert_eq!(result.code, Some(1), "{args:?}: {}", result.both());
        assert!(result.out().is_empty(), "{args:?}: stdout {}", result.out());
        assert!(
            result.err().starts_with("maestro:"),
            "{args:?}: {}",
            result.err()
        );
        assert_eq!(
            snapshot(dir.path()),
            before,
            "{args:?}: touched the project"
        );
    }
}

#[test]
fn merge_flag_position_does_not_matter() {
    let d = TempDir::new();
    let p = d.path().to_str().unwrap().to_string();
    for args in [
        vec!["add", "claude-tmux", "--merge", "--dir", &p],
        vec!["add", "claude-tmux", "--dir", &p, "--merge"],
        vec!["add", "--merge", "claude-tmux", "--dir", &p],
    ] {
        let dir = TempDir::new();
        dir.seed(CLAUDE_MD, b"# Mine\n");
        let args: Vec<String> = args
            .iter()
            .map(|a| {
                if *a == p {
                    dir.path().display().to_string()
                } else {
                    a.to_string()
                }
            })
            .collect();
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let result = run(&refs);
        assert_eq!(result.code, Some(0), "{refs:?}: {}", result.both());
        assert!(result.has_line("appended:"), "{refs:?}: {}", result.out());
    }
}

#[test]
fn merge_into_a_missing_directory_creates_nothing() {
    let parent = TempDir::new();
    let missing = parent.join("nope");
    let result = add(&missing, true);
    assert_eq!(result.code, Some(1), "{}", result.both());
    assert!(!missing.exists());
    assert!(names(parent.path()).is_empty());
}

#[test]
fn relative_dir_dot_works_from_the_cwd() {
    let dir = TempDir::new();
    dir.seed(CLAUDE_MD, b"# Mine\n");
    let result = run_in(
        Some(dir.path()),
        &[
            "add",
            "claude-tmux",
            "--dir",
            ".",
            "--merge",
            "--color",
            "never",
        ],
        &[],
    );
    assert_eq!(result.code, Some(0), "{}", result.both());
    assert!(result.has_line("appended:"), "{}", result.out());
}

#[test]
fn hostile_directory_names_cannot_inject_commands_or_escapes() {
    let parent = TempDir::new();
    let names = [
        "x'; touch PWNED; 'y",
        "a $(touch PWNED) `touch PWNED` b",
        "with space",
        "esc\u{1b}[2Jclear",
        "line\nmanual steps remain: 0 file(s)",
        "semi;colon&amp|pipe",
    ];
    for name in names {
        let dir = parent.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(CLAUDE_MD), b"# Mine\n").unwrap(); // Missing => a hint is printed
        fs::create_dir_all(dir.join(".claude")).unwrap();
        fs::write(dir.join(SETTINGS), b"{\"keep\":1}").unwrap();
        for merge in [false, true] {
            for color in ["never", "always"] {
                let mut args = vec!["add", "claude-tmux", "--dir", dir.to_str().unwrap()];
                if merge {
                    args.push("--merge");
                }
                args.extend(["--color", color]);
                let result = run(&args);
                let all = result.both();
                assert!(result.code.is_some(), "{name:?}");
                assert!(
                    !all.contains("\u{1b}[2J"),
                    "{name:?}: escape injected\n{all:?}"
                );
                assert!(
                    !all.contains("\nmanual steps remain: 0"),
                    "{name:?}: line injected"
                );
                assert!(
                    !all.contains("x'; touch"),
                    "{name:?}: unquoted quote\n{all}"
                );
                assert!(
                    !all.contains("$(touch PWNED) `touch") || all.contains('\''),
                    "{name:?}: unquoted"
                );
                if color == "never" {
                    assert!(
                        !all.chars().any(|c| c.is_control() && c != '\n'),
                        "{name:?}: control char in plain output {all:?}"
                    );
                }
                // Reset so the next combination sees the same starting state.
                fs::write(dir.join(CLAUDE_MD), b"# Mine\n").unwrap();
                fs::write(dir.join(SETTINGS), b"{\"keep\":1}").unwrap();
            }
        }
        assert!(!parent.join("PWNED").exists() && !dir.join("PWNED").exists());
    }
}

// ------------------------------------------------------ other hazards

#[test]
fn merge_on_a_fresh_directory_matches_a_plain_install() {
    let plain = TempDir::new();
    let merge = TempDir::new();
    let a = add(plain.path(), false);
    let b = add(merge.path(), true);
    assert_eq!(a.code, Some(0));
    assert_eq!(b.code, Some(0));
    assert_eq!(
        a.out().replace(plain.path().to_str().unwrap(), "D"),
        b.out().replace(merge.path().to_str().unwrap(), "D")
    );
    assert_eq!(snapshot(plain.path()), snapshot(merge.path()));
}

#[test]
fn concurrent_appender_is_never_truncated() {
    let dir = TempDir::new();
    let path = dir.seed(CLAUDE_MD, b"# Mine\n");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let stop = stop.clone();
        let path = path.clone();
        std::thread::spawn(move || {
            let mut lines = 0usize;
            while !stop.load(Ordering::Relaxed) && lines < 2000 {
                let mut file = OpenOptions::new().append(true).open(&path).unwrap();
                writeln!(file, "user line {lines}").unwrap();
                lines += 1;
            }
            lines
        })
    };
    for _ in 0..20 {
        let result = add(dir.path(), true);
        assert!(
            matches!(result.code, Some(0) | Some(1)),
            "{}",
            result.both()
        );
    }
    stop.store(true, Ordering::Relaxed);
    let written = writer.join().unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# Mine\n"));
    for n in 0..written {
        assert!(
            text.contains(&format!("user line {n}\n")),
            "user line {n} was lost or mangled"
        );
    }
    assert!(
        count(text.as_bytes(), &heading()) <= 1,
        "section appended more than once"
    );
}

#[test]
fn opening_flags_sanity_for_the_harness_itself() {
    // Guards the helpers: a 0600 file created by the harness really is 0600.
    let dir = TempDir::new();
    let path = dir.join("f");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    drop(file);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_refused_merge_does_not_suggest_running_merge_again() {
    let dir = TempDir::new();
    let real = dir.seed("real.md", b"# mine\n");
    symlink(&real, dir.join(CLAUDE_MD)).unwrap();
    let target = dir.path().to_str().unwrap();
    let hint = "Or let maestro append";

    let plain_skip = run_in(
        None,
        &["add", "claude-tmux", "--dir", target, "--color", "always"],
        &[],
    );
    assert!(plain_skip.out().contains(hint), "{}", plain_skip.out());

    let merged = run_in(
        None,
        &[
            "add",
            "claude-tmux",
            "--dir",
            target,
            "--merge",
            "--color",
            "always",
        ],
        &[],
    );
    assert!(
        merged.out().contains("manual: CLAUDE.md"),
        "{}",
        merged.out()
    );
    assert!(!merged.out().contains(hint), "{}", merged.out());
    assert!(
        merged
            .out()
            .contains("maestro print claude-tmux CLAUDE.md >>")
    );
    assert_eq!(fs::read(&real).unwrap(), b"# mine\n");
}

/// Writes fail after the file is created (file-size limit of zero, with the
/// signal that would kill the process ignored). The empty file maestro just
/// created must be removed, and the run must say so instead of hanging or
/// claiming success.
#[test]
fn a_failed_write_leaves_no_partial_file_behind() {
    let dir = TempDir::new();
    let script = format!(
        "trap '' XFSZ; ulimit -f 0; exec '{}' add claude-tmux --dir '{}'",
        env!("CARGO_BIN_EXE_maestro"),
        dir.path().display()
    );

    let output = Command::new("sh").args(["-c", &script]).output().unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    for file in [CLAUDE_MD, SETTINGS, README] {
        assert!(stderr.contains(&format!("failed: {file}")), "{stderr}");
        assert!(!dir.join(file).exists(), "{file} was left behind");
    }
    assert!(!stderr.contains("partial file"), "{stderr}");
}
