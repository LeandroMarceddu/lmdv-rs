//! Annotation sidecars (OI-213): notes pinned to a byte range of a document.
//!
//! An annotation never mutates the Markdown file. It lives in a private JSON
//! sidecar beside the document, named `<file name>.lmdv-annotations.json` (the
//! full leaf, extension included, so `note.md` and `note.txt` never share one).
//! The sidecar carries its own `schema`, so a future version can recognise it.
//!
//! Everything here is blocking I/O and belongs on a worker thread. Writes are
//! atomic (temp file, sync, rename, directory fsync through
//! [`crate::atomic::write_atomic_with`]) and private: a new file is created
//! `0o600` on Unix, and an existing file is forced back to `0o600` after the
//! rename, matching the store's private-state policy. A symlink at the sidecar
//! path is refused rather than replaced.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::atomic::write_atomic_with;
use crate::path_policy::{network_share, reject_network_or_device_within};
use crate::read::{MAX_DOC_BYTES, ReadError};
use crate::write::WriteError;

/// The suffix appended to a document's file name for its sidecar.
pub const ANNOTATION_SUFFIX: &str = ".lmdv-annotations.json";

/// The schema written into a fresh sidecar (see `AnnotationFile::schema`).
///
/// [`AnnotationFile::default`] uses this value, so a newly created sidecar is
/// never saved with an unversioned `schema: 0` by accident.
pub const ANNOTATION_SCHEMA: u32 = 1;

/// Unix mode for a private sidecar. Windows keeps the profile folder's ACL.
#[cfg(unix)]
const PRIVATE_MODE: Option<u32> = Some(0o600);
#[cfg(not(unix))]
const PRIVATE_MODE: Option<u32> = None;

/// One note pinned to a byte range of a document.
///
/// `document` is the canonical absolute path as text, so it is a stable map key
/// and survives across processes; `range` is a half-open byte range into that
/// document's source, and `block_key` identifies the block it belongs to.
#[derive(Clone, serde::Serialize, serde::Deserialize, Debug, PartialEq)]
pub struct Annotation {
    pub document: String,
    pub block_key: String,
    pub range: Range<usize>,
    pub note: String,
}

/// The contents of one sidecar file.
#[derive(Clone, serde::Serialize, serde::Deserialize, Debug)]
pub struct AnnotationFile {
    pub schema: u32,
    pub annotations: Vec<Annotation>,
}

impl Default for AnnotationFile {
    fn default() -> Self {
        Self { schema: ANNOTATION_SCHEMA, annotations: Vec::new() }
    }
}

/// The sidecar path for `document`: its full file name plus [`ANNOTATION_SUFFIX`].
///
/// The sibling stays in the document's own folder; a bare file name resolves in
/// the current directory. The path is purely lexical — no I/O and no
/// canonicalization — so callers can build it before the document is opened.
pub fn sidecar_path(document: &Path) -> PathBuf {
    let name = document.file_name().map_or_else(|| document.as_os_str().to_owned(), |name| name.to_os_string());
    let mut sidecar = OsString::new();
    sidecar.push(name);
    sidecar.push(ANNOTATION_SUFFIX);
    document.with_file_name(sidecar)
}

/// Reads the sidecar at `path`.
///
/// A missing sidecar is [`ReadError::NotFound`]; callers treat that as “no
/// annotations”. A directory, an oversized file and unreadable JSON are errors
/// too. The `schema` field is returned as stored — this loader does not reject a
/// future schema, because [`ReadError`] has no variant for it.
pub fn load(path: &Path) -> Result<AnnotationFile, ReadError> {
    let share = network_share(path);
    reject_network_or_device_within(path, share.as_deref())?;

    let canonical = fs::canonicalize(path).map_err(|source| read_io_error(path, source))?;
    reject_network_or_device_within(&canonical, share.as_deref())?;

    let metadata = fs::metadata(&canonical).map_err(|source| read_io_error(&canonical, source))?;
    if !metadata.is_file() {
        return Err(ReadError::NotRegular(canonical));
    }
    if metadata.len() > MAX_DOC_BYTES {
        return Err(ReadError::TooLarge { len: metadata.len(), max: MAX_DOC_BYTES });
    }

    let bytes = fs::read(&canonical).map_err(|source| read_io_error(&canonical, source))?;
    serde_json::from_slice(&bytes).map_err(|error| ReadError::Io { path: canonical, source: io::Error::other(error) })
}

/// Atomically and privately writes `file` to `path`, replacing any sidecar there.
///
/// The parent folder is created if needed. A symlink at `path` is refused, and
/// an existing directory is reported as [`WriteError::NotRegular`]. The whole
/// document is serialized before the temp file is opened, so a serialization
/// failure never leaves a partial sidecar.
pub fn save(path: &Path, file: &AnnotationFile) -> Result<(), WriteError> {
    let share = network_share(path);
    reject_network_or_device_within(path, share.as_deref())?;

    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(WriteError::Io {
                path: path.to_path_buf(),
                source: io::Error::new(io::ErrorKind::InvalidInput, "refusing to replace a symlink"),
            });
        }
        Ok(metadata) if !metadata.is_file() => return Err(WriteError::NotRegular(path.to_path_buf())),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(WriteError::Io { path: path.to_path_buf(), source }),
    }

    let bytes = serde_json::to_vec_pretty(file)
        .map_err(|error| WriteError::Io { path: path.to_path_buf(), source: io::Error::other(error) })?;
    if bytes.len() as u64 > MAX_DOC_BYTES {
        return Err(WriteError::TooLarge { len: bytes.len() as u64, max: MAX_DOC_BYTES });
    }

    write_atomic_with(path, PRIVATE_MODE, |out| out.write_all(&bytes))
        .map_err(|source| WriteError::Io { path: path.to_path_buf(), source })?;

    // The atomic writer preserves an existing file's mode; force it back to
    // private so an old, loosely-permissioned sidecar becomes private too.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|source| WriteError::Io { path: path.to_path_buf(), source })?;
    }
    Ok(())
}

fn read_io_error(path: &Path, source: io::Error) -> ReadError {
    if source.kind() == io::ErrorKind::NotFound {
        ReadError::NotFound(path.to_path_buf())
    } else {
        ReadError::Io { path: path.to_path_buf(), source }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    use tempfile::TempDir;

    use super::*;
    use crate::path_policy::PathError;

    fn annotation(document: &str, block: &str, start: usize, end: usize, note: &str) -> Annotation {
        Annotation {
            document: document.to_owned(),
            block_key: block.to_owned(),
            range: start..end,
            note: note.to_owned(),
        }
    }

    #[test]
    fn default_file_uses_the_current_schema() {
        let file = AnnotationFile::default();
        assert_eq!(file.schema, ANNOTATION_SCHEMA);
        assert!(file.annotations.is_empty());
    }

    #[test]
    fn sidecar_appends_to_the_full_file_name_in_the_same_folder() {
        let doc = Path::new("/notes/2026/note.md");
        assert_eq!(sidecar_path(doc), PathBuf::from("/notes/2026/note.md.lmdv-annotations.json"));
        let other = Path::new("/notes/2026/note.txt");
        assert_ne!(sidecar_path(doc), sidecar_path(other), "the extension keeps the two apart");
        assert_eq!(sidecar_path(Path::new("plain")), PathBuf::from("plain.lmdv-annotations.json"));
        assert_eq!(ANNOTATION_SUFFIX, ".lmdv-annotations.json");
        assert_eq!(ANNOTATION_SCHEMA, 1);
    }

    #[test]
    fn save_and_load_round_trip_every_field() {
        let temp = TempDir::new().unwrap();
        let doc = temp.path().join("note.md");
        let path = sidecar_path(&doc);
        let file = AnnotationFile {
            schema: ANNOTATION_SCHEMA,
            annotations: vec![
                annotation(&doc.to_string_lossy(), "b1", 3, 9, "first note"),
                annotation(&doc.to_string_lossy(), "b2", 20, 25, "second\nline"),
            ],
        };

        save(&path, &file).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.schema, file.schema);
        assert_eq!(loaded.annotations, file.annotations, "byte ranges and notes survive the JSON round trip");
    }

    #[test]
    fn an_empty_file_is_a_valid_empty_sidecar() {
        let temp = TempDir::new().unwrap();
        let path = sidecar_path(&temp.path().join("note.md"));
        let file = AnnotationFile { schema: ANNOTATION_SCHEMA, annotations: Vec::new() };
        save(&path, &file).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.schema, file.schema);
        assert!(loaded.annotations.is_empty());
    }

    #[test]
    fn a_missing_sidecar_is_not_found_and_a_directory_is_not_regular() {
        let temp = TempDir::new().unwrap();
        let missing = sidecar_path(&temp.path().join("note.md"));
        assert!(matches!(load(&missing), Err(ReadError::NotFound(path)) if path == missing));

        let directory = temp.path().join("folder.lmdv-annotations.json");
        fs::create_dir(&directory).unwrap();
        assert!(matches!(load(&directory), Err(ReadError::NotRegular(_))));
        assert!(matches!(save(&directory, &AnnotationFile::default()), Err(WriteError::NotRegular(_))));
    }

    #[test]
    fn corrupt_json_is_an_io_error() {
        let temp = TempDir::new().unwrap();
        let path = sidecar_path(&temp.path().join("note.md"));
        fs::write(&path, b"{not json").unwrap();
        assert!(matches!(load(&path), Err(ReadError::Io { .. })));
    }

    #[test]
    fn writes_are_atomic_and_leave_no_temporaries() {
        let temp = TempDir::new().unwrap();
        let path = sidecar_path(&temp.path().join("note.md"));
        save(&path, &AnnotationFile { schema: ANNOTATION_SCHEMA, annotations: vec![] }).unwrap();

        let names: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [path.file_name().unwrap().to_string_lossy().into_owned()], "no temp file remains");
    }

    #[cfg(unix)]
    #[test]
    fn a_sidecar_is_private_even_when_it_already_existed() {
        let temp = TempDir::new().unwrap();
        let path = sidecar_path(&temp.path().join("note.md"));
        fs::write(&path, b"{}").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        save(&path, &AnnotationFile { schema: ANNOTATION_SCHEMA, annotations: vec![] }).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_not_replaced() {
        let temp = TempDir::new().unwrap();
        let target = temp.path().join("real.json");
        let link = sidecar_path(&temp.path().join("note.md"));
        fs::write(&target, b"keep").unwrap();
        symlink(&target, &link).unwrap();

        assert!(save(&link, &AnnotationFile::default()).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert!(link.is_symlink());
    }

    #[test]
    fn device_paths_are_refused_before_any_io() {
        // A reserved device name is rejected on every platform, unlike a
        // verbatim drive which Windows treats as an ordinary local path.
        let path = sidecar_path(Path::new("CON"));
        assert_eq!(path, PathBuf::from("CON.lmdv-annotations.json"));
        assert!(matches!(load(&path), Err(ReadError::Path(PathError::Device))));
        assert!(matches!(save(&path, &AnnotationFile::default()), Err(WriteError::Path(PathError::Device))));
    }
}
