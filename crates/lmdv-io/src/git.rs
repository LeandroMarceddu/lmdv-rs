//! Read-only Git worktree status through the local `git` binary (OI-227).
//!
//! Everything here runs on a worker. The program has a fixed name, a fixed
//! argument list and a fixed working directory: no shell parses anything and a
//! file name can never become a switch. Only three commands are ever run —
//! `git status --porcelain=v1 -z`, `git rev-parse --show-toplevel` and
//! `git show HEAD:<path>` — and neither writes
//! to the repository, talks to a network or polls on its own. The caller decides
//! when to ask; a refusal is returned as [`GitError`] and the UI leaves its
//! badges alone.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long one `git` process may run before it is killed.
///
/// A local status call is milliseconds; five seconds only covers a cold disk or
/// a pathological hook, and keeps a hung binary from freezing a worker forever.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// The program name used in production. Tests pass their own via the private
/// `*_with` seams, so no test has to mutate the process-wide `PATH`.
const GIT_PROGRAM: &str = "git";

/// The one worktree state a path can carry, as reported by porcelain v1.
///
/// The app needs a short badge and an accessible label; it maps the variant to
/// its own localized strings, so this crate stays independent of the catalogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GitFileStatus {
    /// Worktree content differs from the index (` M`).
    Modified,
    /// A change is staged in the index (`M `, `A `, `D `).
    Staged,
    /// An untracked file (`??`).
    Untracked,
    /// A deletion in the worktree (` D`).
    Deleted,
    /// A rename or copy (`R `, ` R`).
    Renamed,
    /// An unmerged/conflicted path (`UU`, `AA`, `DD`).
    Conflicted,
}

impl GitFileStatus {
    /// The single letter the browser draws next to the file name.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Staged => "A",
            Self::Untracked => "U",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Conflicted => "C",
        }
    }

    /// The i18n base name for the accessible label, used by the app.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Modified => "modified",
            Self::Staged => "staged",
            Self::Untracked => "untracked",
            Self::Deleted => "deleted",
            Self::Renamed => "renamed",
            Self::Conflicted => "conflicted",
        }
    }
}

/// The status of one folder at one instant.
///
/// Paths are repository-relative and use the spelling `git` reports (forward
/// slashes). A path absent from `files` is clean or ignored; a missing entry is
/// never taken as a change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitStatus {
    /// The worktree root `git` reported, when it could be read. Porcelain paths
    /// are relative to this folder, not to the folder status was asked for.
    pub root: Option<PathBuf>,
    /// Changed paths and their worktree state.
    pub files: BTreeMap<PathBuf, GitFileStatus>,
}

impl GitStatus {
    /// The state of `relative`, if it is listed.
    pub fn get(&self, relative: &Path) -> Option<GitFileStatus> {
        self.files.get(relative).copied()
    }

    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// How many changed paths this snapshot carries.
    pub fn len(&self) -> usize {
        self.files.len()
    }
}

/// Why a status or HEAD read could not be answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitError {
    /// `git` is not installed (or the configured program cannot be spawned).
    Unavailable,
    /// The folder is not inside a worktree (`git status` refused it).
    NotARepo,
    /// The process did not finish within [`GIT_TIMEOUT`].
    TimedOut,
    /// Any other process/spawn failure, with the underlying message.
    Failed(String),
}

impl std::fmt::Display for GitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("git is not available"),
            Self::NotARepo => f.write_str("not a Git repository"),
            Self::TimedOut => f.write_str("git did not answer in time"),
            Self::Failed(error) => write!(f, "git failed: {error}"),
        }
    }
}

impl std::error::Error for GitError {}

/// Reads `git status --porcelain` for `folder`.
///
/// No polling, no network and no writes: one short-lived process with a fixed
/// argv. `folder` is only the child's working directory, never an argument.
pub fn git_status(folder: &Path) -> Result<GitStatus, GitError> {
    git_status_with(GIT_PROGRAM, folder)
}

fn git_status_with(program: &str, folder: &Path) -> Result<GitStatus, GitError> {
    let args = ["status", "--porcelain=v1", "-z", "--untracked-files=normal"];
    let raw = run_git(program, folder, &args)?;
    let mut status = parse_porcelain_v1_z(&raw);
    // The second, optional read only resolves the folder for path matching; its
    // failure never discards a status we already have.
    if let Ok(root) = git_worktree_root_with(program, folder) {
        status.root = Some(root);
    }
    Ok(status)
}

/// The worktree root that contains `folder`, as `git` reports it (OI-233).
///
/// One fixed-argv `git rev-parse --show-toplevel` with `folder` as the child's
/// working directory — the folder is never an argument. This is deliberately a
/// separate read so "Diff against HEAD" can resolve its root from the current
/// document without depending on a prior status request or on the browser's
/// (possibly subfolder) root.
pub fn git_worktree_root(folder: &Path) -> Result<PathBuf, GitError> {
    git_worktree_root_with(GIT_PROGRAM, folder)
}

fn git_worktree_root_with(program: &str, folder: &Path) -> Result<PathBuf, GitError> {
    let raw = run_git(program, folder, &["rev-parse", "--show-toplevel"])?;
    let decoded = String::from_utf8_lossy(&raw);
    let text = decoded.trim();
    if text.is_empty() {
        return Err(GitError::NotARepo);
    }
    Ok(PathBuf::from(text))
}

/// Reads the committed version of one tracked file: `git show HEAD:<path>`.
///
/// The path is the second part of one argument, so even a name beginning with a
/// dash cannot be read as a switch. A file that is new or deleted in HEAD
/// returns [`GitError::Failed`]; the caller shows a notice and opens no compare.
pub fn git_head_file(folder: &Path, relative: &Path) -> Result<String, GitError> {
    git_head_file_with(GIT_PROGRAM, folder, relative)
}

fn git_head_file_with(program: &str, folder: &Path, relative: &Path) -> Result<String, GitError> {
    let name = relative.to_string_lossy().replace('\\', "/");
    let name = name.trim_start_matches("./");
    let spec = format!("HEAD:{name}");
    let args = ["show", spec.as_str()];
    let raw = run_git(program, folder, &args)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

/// Reads `HEAD:<path>` for one document, resolving its worktree root at call
/// time from the document's own folder (OI-233).
///
/// `git show HEAD:…` always names a path relative to the repository root, not
/// to the child's working directory. A browser rooted in a subfolder therefore
/// cannot build that path from its own root; here `git rev-parse
/// --show-toplevel` runs in the document's folder and the relative path is
/// measured from the returned root. No prior status request is needed. A
/// refusal is the usual [`GitError`], which the caller turns into a notice.
pub fn git_head_file_from_path(file: &Path) -> Result<String, GitError> {
    git_head_file_from_path_with(GIT_PROGRAM, file)
}

fn git_head_file_from_path_with(program: &str, file: &Path) -> Result<String, GitError> {
    let folder = file.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let root = git_worktree_root_with(program, folder)?;
    let relative = relative_to_root(file, &root).ok_or(GitError::NotARepo)?;
    git_head_file_with(program, &root, &relative)
}

/// `file` relative to the worktree root its folder reported.
///
/// The document's spelling and git's root are usually both canonical; when
/// they are not, canonicalize both to recover the same relative path.
fn relative_to_root(file: &Path, root: &Path) -> Option<PathBuf> {
    if let Ok(relative) = file.strip_prefix(root) {
        return Some(relative.to_path_buf());
    }
    let canonical_file = std::fs::canonicalize(file).ok()?;
    let canonical_root = std::fs::canonicalize(root).ok()?;
    canonical_file.strip_prefix(&canonical_root).ok().map(Path::to_path_buf)
}

/// Runs one `git` command with fixed arguments and a bounded lifetime.
///
/// stdout is drained on a helper thread while the caller waits: `git status` on
/// a large repository can exceed the pipe buffer, and a child blocked on a full
/// pipe would otherwise be killed as a false timeout.
fn run_git(program: &str, folder: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                GitError::Unavailable
            } else {
                GitError::Failed(error.to_string())
            }
        })?;
    let stdout = child.stdout.take().ok_or_else(|| GitError::Failed("no git output pipe".to_owned()))?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut stdout = stdout;
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + GIT_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().map_err(|_| GitError::Failed("the git reader panicked".to_owned()))?;
                let bytes = bytes.map_err(|error| GitError::Failed(error.to_string()))?;
                if status.success() {
                    return Ok(bytes);
                }
                // `git status` is only ever refused for a folder that is not a
                // worktree; a HEAD read of a missing path is reported as Failed
                // by the caller, which knows which command it asked for.
                return Err(GitError::NotARepo);
            }
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(GitError::Failed(error.to_string()));
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(GitError::TimedOut);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Parses `git status --porcelain=v1 -z` output.
///
/// Each record is `XY path`, NUL-terminated; a rename/copy carries a second
/// NUL-separated path (the old name) that we consume but do not badge. Raw
/// bytes are used because `-z` disables git's C-style quoting of odd names.
fn parse_porcelain_v1_z(raw: &[u8]) -> GitStatus {
    let mut status = GitStatus::default();
    let mut parts = raw.split(|&byte| byte == 0).peekable();
    while let Some(record) = parts.next() {
        if record.len() < 4 {
            continue;
        }
        let x = record[0];
        let y = record[1];
        if record[2] != b' ' {
            continue;
        }
        let path = &record[3..];
        // Renames and copies have the source path in the next field.
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            let _ = parts.next();
        }
        let state = match (x, y) {
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => GitFileStatus::Conflicted,
            (b'R', _) | (_, b'R') => GitFileStatus::Renamed,
            (b'!', _) | (_, b'!') => continue,
            (b'?', b'?') => GitFileStatus::Untracked,
            (b' ', b'?') => GitFileStatus::Untracked,
            (_, b'D') if x == b' ' => GitFileStatus::Deleted,
            (_, b' ') if x != b' ' => GitFileStatus::Staged,
            (b' ', b'M') | (b' ', b'T') => GitFileStatus::Modified,
            (_, _) if x != b' ' => GitFileStatus::Staged,
            (_, _) if y != b' ' => GitFileStatus::Modified,
            _ => continue,
        };
        let relative = PathBuf::from(String::from_utf8_lossy(path).into_owned());
        status.files.insert(relative, state);
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> tempfile::TempDir {
        tempfile::TempDir::new().expect("a temporary folder")
    }

    fn git_or_skip() -> Option<()> {
        Command::new(GIT_PROGRAM).arg("--version").output().ok().filter(|out| out.status.success()).map(|_| ())
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new(GIT_PROGRAM).args(args).current_dir(dir).status().expect("git runs");
        assert!(status.success(), "git {args:?} failed");
    }

    #[test]
    fn a_missing_git_is_a_clear_refusal() {
        let dir = temp_dir();
        let error = git_status_with("/definitely/not/a/git/binary", dir.path()).unwrap_err();
        assert_eq!(error, GitError::Unavailable);
    }

    #[test]
    fn a_folder_without_a_repo_is_a_clear_refusal() {
        if git_or_skip().is_none() {
            return;
        }
        // The test suite runs with TMPDIR inside the checkout, so git would
        // discover the checkout's .git above a normal TempDir. Use a location
        // outside the worktree for this case.
        let path = std::path::PathBuf::from(format!("/tmp/lmdv-git-norepo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let error = git_status(&path).unwrap_err();
        std::fs::remove_dir_all(&path).ok();
        assert_eq!(error, GitError::NotARepo);
    }

    #[test]
    fn a_temp_repo_reports_modified_staged_and_untracked_files() {
        // Spawning a child forks the test process; keep single-instance
        // claims from observing that fork window (see SPAWN_TESTS).
        let _spawn = crate::SPAWN_TESTS.lock().unwrap_or_else(|p| p.into_inner());
        if git_or_skip().is_none() {
            return;
        }
        let dir = temp_dir();
        let root = dir.path();
        git(root, &["init", "-q"]);
        git(root, &["config", "user.email", "test@example.invalid"]);
        git(root, &["config", "user.name", "Test"]);
        git(root, &["config", "commit.gpgsign", "false"]);

        std::fs::write(root.join("clean.md"), "one\n").unwrap();
        std::fs::write(root.join("staged.md"), "two\n").unwrap();
        std::fs::write(root.join("modified.md"), "three\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "initial"]);

        std::fs::write(root.join("staged.md"), "staged change\n").unwrap();
        git(root, &["add", "staged.md"]);
        std::fs::write(root.join("modified.md"), "worktree change\n").unwrap();
        std::fs::write(root.join("new.md"), "untracked\n").unwrap();

        let status = git_status(root).unwrap();
        assert_eq!(status.root.as_deref(), Some(root), "porcelain paths are relative to the worktree");
        assert_eq!(status.get(Path::new("staged.md")), Some(GitFileStatus::Staged));
        assert_eq!(status.get(Path::new("modified.md")), Some(GitFileStatus::Modified));
        assert_eq!(status.get(Path::new("new.md")), Some(GitFileStatus::Untracked));
        assert_eq!(status.get(Path::new("clean.md")), None);
        assert_eq!(status.len(), 3);

        let head = git_head_file(root, Path::new("modified.md")).unwrap();
        assert_eq!(head, "three\n");
        assert!(git_head_file(root, Path::new("new.md")).is_err(), "an untracked file has no HEAD version");
    }

    #[test]
    fn porcelain_parsing_handles_renames_and_every_code() {
        let raw = b"M  a.md\0 M b.md\0?? c.md\0R  d.md\0old.md\0 D e.md\0UU f.md\0!! g.md\0";
        let status = parse_porcelain_v1_z(raw);
        assert_eq!(status.get(Path::new("a.md")), Some(GitFileStatus::Staged));
        assert_eq!(status.get(Path::new("b.md")), Some(GitFileStatus::Modified));
        assert_eq!(status.get(Path::new("c.md")), Some(GitFileStatus::Untracked));
        assert_eq!(status.get(Path::new("d.md")), Some(GitFileStatus::Renamed));
        assert_eq!(status.get(Path::new("e.md")), Some(GitFileStatus::Deleted));
        assert_eq!(status.get(Path::new("f.md")), Some(GitFileStatus::Conflicted));
        assert_eq!(status.get(Path::new("g.md")), None, "ignored files carry no badge");
        assert_eq!(status.get(Path::new("old.md")), None, "a rename's source is consumed");
    }

    #[test]
    fn a_name_with_spaces_and_a_dash_is_still_one_path() {
        // Spawning a child forks the test process; keep single-instance
        // claims from observing that fork window (see SPAWN_TESTS).
        let _spawn = crate::SPAWN_TESTS.lock().unwrap_or_else(|p| p.into_inner());
        let raw = b"?? - odd name.md\0";
        let status = parse_porcelain_v1_z(raw);
        assert_eq!(status.get(Path::new("- odd name.md")), Some(GitFileStatus::Untracked));
    }

    #[test]
    fn a_nested_document_resolves_its_root_without_a_prior_status_request() {
        // Spawning a child forks the test process; keep single-instance
        // claims from observing that fork window (see SPAWN_TESTS).
        let _spawn = crate::SPAWN_TESTS.lock().unwrap_or_else(|p| p.into_inner());
        if git_or_skip().is_none() {
            return;
        }
        let dir = temp_dir();
        let root = dir.path();
        git(root, &["init", "-q"]);
        git(root, &["config", "user.email", "test@example.invalid"]);
        git(root, &["config", "user.name", "Test"]);
        git(root, &["config", "commit.gpgsign", "false"]);

        let nested = root.join("sub").join("deep folder");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("- note.md");
        std::fs::write(&file, "committed\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "nested"]);
        std::fs::write(&file, "worktree edit\n").unwrap();

        // No `git_status` call anywhere: the root comes from the document.
        assert_eq!(git_worktree_root(&nested).unwrap(), std::fs::canonicalize(root).unwrap());
        assert_eq!(git_head_file_from_path(&file).unwrap(), "committed\n");
        // A name beginning with a dash is still one path, not a switch.
        assert!(git_head_file_from_path(&nested.join("missing.md")).is_err());
    }

    #[test]
    fn a_document_outside_a_worktree_is_a_clear_refusal() {
        // Spawning a child forks the test process; keep single-instance
        // claims from observing that fork window (see SPAWN_TESTS).
        let _spawn = crate::SPAWN_TESTS.lock().unwrap_or_else(|p| p.into_inner());
        if git_or_skip().is_none() {
            return;
        }
        let path = std::path::PathBuf::from(format!("/tmp/lmdv-git-norepo-head-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let file = path.join("note.md");
        std::fs::write(&file, "no repo\n").unwrap();
        let error = git_head_file_from_path(&file).unwrap_err();
        std::fs::remove_dir_all(&path).ok();
        assert_eq!(error, GitError::NotARepo);
    }
}
