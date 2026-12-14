//! Moving a file with no overwrite (OI-244).
//!
//! The app's rename/move flow validates the target on a worker before it asks
//! for confirmation, then moves the file through [`move_file`]. The move
//! itself is atomic with respect to an existing target: the target is created
//! with a hard link (or `create_new` on a cross-device copy fallback), so a
//! file that appears between validation and the move is never overwritten.
//! Parent folders are never created here: a missing folder is an error the
//! dialog reports.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Why a rename/move could not be prepared or performed.
#[derive(Debug, thiserror::Error)]
pub enum RenameError {
    #[error("enter a file name")]
    EmptyName,
    #[error("the file name must be a single name without folder separators: {0}")]
    InvalidName(String),
    #[error("the folder does not exist: {0}")]
    MissingParent(PathBuf),
    #[error("a file already exists at {0}")]
    TargetExists(PathBuf),
    #[error("the source file no longer exists: {0}")]
    SourceMissing(PathBuf),
    #[error("the source is not a regular file: {0}")]
    NotRegular(PathBuf),
    #[error("the file already has that name and folder")]
    SamePath,
    #[error("{source}")]
    Io {
        from: PathBuf,
        to: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl RenameError {
    fn io(from: &Path, to: &Path, source: io::Error) -> Self {
        Self::Io { from: from.to_path_buf(), to: to.to_path_buf(), source }
    }
}

/// Computes the target path from the old path, the edited name and the folder
/// field, without touching the filesystem.
///
/// An empty folder keeps the file's current folder; a relative folder resolves
/// against the current folder and an absolute folder is used as written. The
/// name must be one path component. `../` folding is lexical, as everywhere
/// else in the app.
pub fn compute_target(old_path: &Path, name: &str, folder: &str) -> Result<PathBuf, RenameError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(RenameError::EmptyName);
    }
    if name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || Path::new(name).file_name().and_then(|part| part.to_str()) != Some(name)
    {
        return Err(RenameError::InvalidName(name.to_owned()));
    }
    let old_absolute = crate::absolute_lexical(old_path);
    let old_parent = old_path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let folder = folder.trim();
    let folder_path = if folder.is_empty() {
        old_parent.to_path_buf()
    } else {
        let raw = Path::new(folder);
        if raw.is_absolute() { raw.to_path_buf() } else { old_parent.join(raw) }
    };
    let target = crate::absolute_lexical(&folder_path).join(name);
    if target == old_absolute {
        return Err(RenameError::SamePath);
    }
    Ok(target)
}

/// Validates a target on disk and returns its canonical spelling.
///
/// The source must still be a regular file, the target's parent must already
/// exist as a folder, and the target itself must not exist (including a broken
/// symlink).
pub fn prepare_move(from: &Path, to: &Path) -> Result<PathBuf, RenameError> {
    let from_abs = crate::absolute_lexical(from);
    let meta = match fs::metadata(&from_abs) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(RenameError::SourceMissing(from_abs)),
        Err(source) => return Err(RenameError::io(&from_abs, to, source)),
    };
    if !meta.is_file() {
        return Err(RenameError::NotRegular(from_abs));
    }
    let to_abs = crate::absolute_lexical(to);
    if to_abs == from_abs {
        return Err(RenameError::SamePath);
    }
    let parent = to_abs.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let canonical_parent = match fs::canonicalize(parent) {
        Ok(parent) if parent.is_dir() => parent,
        Ok(_) | Err(_) => return Err(RenameError::MissingParent(parent.to_path_buf())),
    };
    let Some(name) = to_abs.file_name() else {
        return Err(RenameError::MissingParent(parent.to_path_buf()));
    };
    let target = canonical_parent.join(name);
    if target == from_abs {
        return Err(RenameError::SamePath);
    }
    match fs::symlink_metadata(&target) {
        Ok(_) => return Err(RenameError::TargetExists(target)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(RenameError::io(&from_abs, &target, source)),
    }
    Ok(target)
}

/// Moves `from` to `to`, never overwriting an existing target, and returns the
/// canonical path of the moved file.
///
/// A same-filesystem move is a hard link followed by unlinking the source, so
/// the target creation itself fails atomically if it already exists. A
/// cross-device (or hard-link-unsupported) move copies into a `create_new`
/// target, syncs, preserves permissions, and only then removes the source.
pub fn move_file(from: &Path, to: &Path) -> Result<PathBuf, RenameError> {
    let target = prepare_move(from, to)?;
    let from_abs = crate::absolute_lexical(from);
    match fs::hard_link(&from_abs, &target) {
        Ok(()) => {
            if let Err(source) = fs::remove_file(&from_abs) {
                // Roll the new name back so a failed move leaves no duplicate.
                let _ = fs::remove_file(&target);
                return Err(RenameError::io(&from_abs, &target, source));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(RenameError::TargetExists(target));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(RenameError::SourceMissing(from_abs));
        }
        Err(_) => copy_move(&from_abs, &target)?,
    }
    sync_parent(&target);
    Ok(target)
}

/// Cross-device fallback: create the target exclusively, copy bytes, fsync it,
/// preserve the source mode where the platform has one, then remove the source.
fn copy_move(from: &Path, to: &Path) -> Result<(), RenameError> {
    let meta = fs::metadata(from).map_err(|source| RenameError::io(from, to, source))?;
    let mut source = File::open(from).map_err(|error| RenameError::io(from, to, error))?;
    let mut target = match OpenOptions::new().write(true).create_new(true).open(to) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(RenameError::TargetExists(to.to_path_buf()));
        }
        Err(error) => return Err(RenameError::io(from, to, error)),
    };
    let result = (|| -> io::Result<()> {
        io::copy(&mut source, &mut target)?;
        target.sync_all()?;
        drop(target);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = meta.permissions().mode() & 0o7777;
            fs::set_permissions(to, fs::Permissions::from_mode(mode))?;
        }
        #[cfg(not(unix))]
        let _ = &meta;
        fs::remove_file(from)?;
        Ok(())
    })();
    if let Err(source) = result {
        let _ = fs::remove_file(to);
        return Err(RenameError::io(from, to, source));
    }
    Ok(())
}

fn sync_parent(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    #[test]
    fn target_computation_handles_rename_move_folder_and_errors() {
        let old = Path::new("/docs/notes/target.md");
        assert_eq!(compute_target(old, "renamed.md", "").unwrap(), PathBuf::from("/docs/notes/renamed.md"));
        assert_eq!(
            compute_target(old, "renamed.md", "/docs/archive").unwrap(),
            PathBuf::from("/docs/archive/renamed.md")
        );
        assert_eq!(compute_target(old, "renamed.md", "../archive").unwrap(), PathBuf::from("/docs/archive/renamed.md"));
        assert_eq!(compute_target(old, "renamed.md", ".").unwrap(), PathBuf::from("/docs/notes/renamed.md"));
        assert_eq!(compute_target(old, " renamed.md ", "").unwrap(), PathBuf::from("/docs/notes/renamed.md"));

        assert!(matches!(compute_target(old, "   ", ""), Err(RenameError::EmptyName)));
        assert!(matches!(compute_target(old, "a/b.md", ""), Err(RenameError::InvalidName(_))));
        assert!(matches!(compute_target(old, "..", ""), Err(RenameError::InvalidName(_))));
        assert!(matches!(compute_target(old, "target.md", ""), Err(RenameError::SamePath)));
    }

    #[test]
    fn moving_refuses_collisions_and_missing_parents() {
        let temp = TempDir::new().unwrap();
        let from = temp.path().join("one.md");
        let existing = temp.path().join("two.md");
        write(&from, "one\n");
        write(&existing, "two\n");

        let refused = move_file(&from, &existing).unwrap_err();
        assert!(matches!(refused, RenameError::TargetExists(path) if path == fs::canonicalize(&existing).unwrap()));
        assert_eq!(fs::read_to_string(&from).unwrap(), "one\n", "the source stays");
        assert_eq!(fs::read_to_string(&existing).unwrap(), "two\n", "the existing target is untouched");

        let missing = temp.path().join("missing/two.md");
        assert!(matches!(move_file(&from, &missing).unwrap_err(), RenameError::MissingParent(_)));
        assert_eq!(fs::read_to_string(&from).unwrap(), "one\n");
        assert!(!missing.exists());
    }

    #[test]
    fn moving_into_another_folder_succeeds_and_removes_the_old_name() {
        let temp = TempDir::new().unwrap();
        let from = temp.path().join("notes/one.md");
        let to = temp.path().join("archive/renamed.md");
        write(&from, "body\n");
        fs::create_dir_all(to.parent().unwrap()).unwrap();

        let expected = fs::canonicalize(to.parent().unwrap()).unwrap().join("renamed.md");
        assert!(matches!(prepare_move(&from, &to), Ok(path) if path == expected));
        let moved = move_file(&from, &to).unwrap();
        assert_eq!(moved, fs::canonicalize(&to).unwrap());
        assert_eq!(fs::read_to_string(&to).unwrap(), "body\n");
        assert!(!from.exists());
    }

    #[test]
    fn moving_a_missing_source_is_reported() {
        let temp = TempDir::new().unwrap();
        let from = temp.path().join("gone.md");
        let to = temp.path().join("new.md");
        assert!(matches!(move_file(&from, &to).unwrap_err(), RenameError::SourceMissing(_)));
        assert!(!to.exists());
    }
}
