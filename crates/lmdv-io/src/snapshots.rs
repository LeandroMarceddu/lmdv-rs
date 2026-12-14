//! Bounded local version history created on save (OI-224).
//!
//! Every successful save can leave one private copy under the state directory.
//! Copies are keyed by the document's path, capped in count and total bytes and
//! deduplicated against the newest copy, so repeated saves of unchanged text
//! never grow history. All filesystem work lives here: handlers and views only
//! enqueue [`crate::JobHub`](../../lmdv_app/jobs/struct.JobHub.html)-side jobs
//! and read the plain values returned below.
//!
//! A snapshot stores the LF-normalized buffer, not the CRLF bytes written to
//! disk. Restoring goes through the application's ordinary save path, which
//! reapplies the document's current EOL/BOM policy and its conflict check.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lmdv_core::Eol;
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic_with;

/// The on-disk schema. An unknown schema is ignored, never migrated in place.
const SCHEMA: u32 = 1;
const APP: &str = "lmdv";
const SUFFIX: &str = ".json";

/// Maximum number of copies kept for one document.
pub const MAX_SNAPSHOTS: usize = 20;
/// Maximum total bytes of all copies for one document.
pub const MAX_SNAPSHOT_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// A copy larger than this is not stored (the normal save already wrote it).
pub const MAX_SNAPSHOT_BYTES: u64 = 2 * 1024 * 1024;

/// One stored version, as shown in the history panel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotMeta {
    /// Stable, file-name-safe id; also the file stem.
    pub id: String,
    /// Wall-clock milliseconds when the copy was made.
    pub saved_at_ms: u64,
    /// LF buffer bytes in the copy.
    pub bytes: u64,
    /// The document path at save time, for display only.
    pub source_path: String,
}

/// A full version: its metadata and LF text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub meta: SnapshotMeta,
    pub text: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("the snapshot store could not be read: {0}")]
    Io(#[from] io::Error),
    #[error("a snapshot file is not valid: {0}")]
    Invalid(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SnapshotFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    app: String,
    meta: SnapshotMeta,
    text: String,
}

/// The folder that holds every document's versions.
pub fn snapshot_dir(dirs: &crate::AppDirs) -> PathBuf {
    dirs.state.join("snapshots")
}

/// The stable, file-name-safe key for a document path.
///
/// The path is used as written (normal separators); no filesystem access is
/// needed, so this is safe to call in a handler.
pub fn key_for(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    blake3::hash(normalized.as_bytes()).to_hex()[..16].to_owned()
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |duration| duration.as_millis() as u64)
}

fn read_record(path: &Path) -> Result<Option<SnapshotFile>, SnapshotError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let record: SnapshotFile = match serde_json::from_slice(&bytes) {
        Ok(record) => record,
        Err(error) => return Err(SnapshotError::Invalid(format!("{}: {error}", path.display()))),
    };
    if record.schema != SCHEMA || record.app != APP {
        return Err(SnapshotError::Invalid(format!("{}: unknown schema", path.display())));
    }
    Ok(Some(record))
}

/// Snapshot files for `path` in ascending id order (oldest first).
fn files_for(root: &Path, key: &str) -> Result<Vec<PathBuf>, SnapshotError> {
    let prefix = format!("{key}-");
    let mut files = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(files),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) && name.ends_with(SUFFIX) {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files)
}

/// Records one version of `text` for `path`, pruning old copies afterwards.
///
/// `Ok(None)` means no new copy was needed: the text is identical to the newest
/// version or exceeds [`MAX_SNAPSHOT_BYTES`]. The caller should treat that as a
/// successful no-op. A failed snapshot never affects the save that triggered it.
pub fn record(dirs: &crate::AppDirs, path: &Path, text: &str, eol: Eol) -> Result<Option<SnapshotMeta>, SnapshotError> {
    let _ = eol; // the LF buffer is stored; restore reapplies the document's EOL.
    let bytes = text.len() as u64;
    if bytes > MAX_SNAPSHOT_BYTES {
        return Ok(None);
    }
    let key = key_for(path);
    let root = snapshot_dir(dirs);
    let files = files_for(&root, &key)?;
    if let Some(newest) = files.last()
        && let Some(record) = read_record(newest)?
        && record.text == text
    {
        return Ok(None);
    }
    let millis = now_ms();
    let mut sequence = 0u32;
    loop {
        let id = format!("{key}-{millis:013}-{sequence:04}");
        if !files.iter().any(|file| file.file_stem() == Some(std::ffi::OsStr::new(&id))) {
            break;
        }
        sequence = sequence.saturating_add(1);
    }
    let meta = SnapshotMeta {
        id: format!("{key}-{millis:013}-{sequence:04}"),
        saved_at_ms: millis,
        bytes,
        source_path: path.to_string_lossy().into_owned(),
    };
    let file = root.join(format!("{}{SUFFIX}", meta.id));
    let record = SnapshotFile { schema: SCHEMA, app: APP.to_owned(), meta: meta.clone(), text: text.to_owned() };
    let payload = serde_json::to_vec(&record)
        .map_err(|error| SnapshotError::Invalid(format!("cannot encode a snapshot: {error}")))?;
    write_atomic_with(&file, None, |writer| writer.write_all(&payload))?;
    prune(&root, &key)?;
    Ok(Some(meta))
}

/// Enforces the count and total-byte caps, removing the oldest copies first.
pub fn prune(root: &Path, key: &str) -> Result<(), SnapshotError> {
    let mut files = files_for(root, key)?;
    let mut total = 0u64;
    let mut valid = Vec::new();
    for file in &files {
        match read_record(file) {
            Ok(Some(record)) => {
                total += record.meta.bytes;
                valid.push(file.clone());
            }
            // A foreign or broken copy is never restored; drop it below.
            _ => {
                let _ = crate::remove_file(file);
            }
        }
    }
    files = valid;
    let mut index = 0usize;
    while files.len() - index > MAX_SNAPSHOTS || total > MAX_SNAPSHOT_TOTAL_BYTES {
        if index >= files.len() {
            break;
        }
        let file = &files[index];
        if let Ok(Some(record)) = read_record(file) {
            total = total.saturating_sub(record.meta.bytes);
        }
        crate::remove_file(file)?;
        index += 1;
    }
    Ok(())
}

/// All versions of `path`, newest first.
pub fn list(dirs: &crate::AppDirs, path: &Path) -> Result<Vec<SnapshotMeta>, SnapshotError> {
    let root = snapshot_dir(dirs);
    let key = key_for(path);
    let mut versions = Vec::new();
    for file in files_for(&root, &key)? {
        // A foreign or truncated copy is skipped, never surfaced as an error;
        // the next prune removes it.
        if let Ok(Some(record)) = read_record(&file) {
            versions.push(record.meta);
        }
    }
    versions.sort_by(|left, right| right.id.cmp(&left.id));
    Ok(versions)
}

/// Reads one version by id. An id that does not belong to `path` is invalid.
pub fn load(dirs: &crate::AppDirs, path: &Path, id: &str) -> Result<Snapshot, SnapshotError> {
    let key = key_for(path);
    if !id.starts_with(&format!("{key}-")) || id.contains(['/', '\\']) {
        return Err(SnapshotError::Invalid("the version does not belong to this document".to_owned()));
    }
    let file = snapshot_dir(dirs).join(format!("{id}{SUFFIX}"));
    let record = read_record(&file)?.ok_or_else(|| SnapshotError::Invalid("the version is gone".to_owned()))?;
    Ok(Snapshot { meta: record.meta, text: record.text })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(root: &Path) -> crate::AppDirs {
        crate::AppDirs {
            config: root.join("config"),
            data: root.join("data"),
            cache: root.join("cache"),
            state: root.join("state"),
            logs: root.join("state/logs"),
            portable: false,
            instance_id: "test".to_owned(),
        }
    }

    #[test]
    fn a_save_leaves_one_version_and_repeating_it_does_not_grow_history() {
        let temp = tempfile::TempDir::new().unwrap();
        let dirs = dirs(temp.path());
        let path = temp.path().join("note.md");
        let first = record(&dirs, &path, "one\n", Eol::Lf).unwrap().expect("first version");
        assert_eq!(load(&dirs, &path, &first.id).unwrap().text, "one\n");
        assert!(record(&dirs, &path, "one\n", Eol::Lf).unwrap().is_none(), "identical text is deduplicated");
        let second = record(&dirs, &path, "two\n", Eol::Lf).unwrap().expect("second version");
        assert_ne!(first.id, second.id);
        let versions = list(&dirs, &path).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].id, second.id, "newest first");
    }

    #[test]
    fn versions_are_isolated_per_document_and_reject_a_foreign_id() {
        let temp = tempfile::TempDir::new().unwrap();
        let dirs = dirs(temp.path());
        let a = temp.path().join("a.md");
        let b = temp.path().join("b.md");
        let version = record(&dirs, &a, "a\n", Eol::Lf).unwrap().unwrap();
        assert!(list(&dirs, &b).unwrap().is_empty());
        assert!(load(&dirs, &b, &version.id).is_err(), "another document cannot read this version");
        assert!(load(&dirs, &a, "../escape").is_err(), "ids cannot escape the store");
    }

    #[test]
    fn the_count_and_total_byte_caps_prune_the_oldest_versions() {
        let temp = tempfile::TempDir::new().unwrap();
        let dirs = dirs(temp.path());
        let path = temp.path().join("note.md");
        // Distinct text each time so dedupe does not short-circuit.
        for index in 0..(MAX_SNAPSHOTS + 4) {
            assert!(record(&dirs, &path, &format!("version {index}\n"), Eol::Lf).unwrap().is_some());
        }
        let versions = list(&dirs, &path).unwrap();
        assert_eq!(versions.len(), MAX_SNAPSHOTS, "the count cap holds");
        let newest = versions.first().unwrap();
        assert_eq!(load(&dirs, &path, &newest.id).unwrap().text, format!("version {}\n", MAX_SNAPSHOTS + 3));
        let oldest = versions.last().unwrap();
        assert_eq!(load(&dirs, &path, &oldest.id).unwrap().text, "version 4\n");
    }

    #[test]
    fn a_copy_over_the_size_cap_is_skipped() {
        let temp = tempfile::TempDir::new().unwrap();
        let dirs = dirs(temp.path());
        let path = temp.path().join("note.md");
        let text = "x".repeat(MAX_SNAPSHOT_BYTES as usize + 1);
        assert!(record(&dirs, &path, &text, Eol::CrLf).unwrap().is_none());
        assert!(list(&dirs, &path).unwrap().is_empty());
    }

    #[test]
    fn a_foreign_or_broken_file_is_not_listed() {
        let temp = tempfile::TempDir::new().unwrap();
        let dirs = dirs(temp.path());
        let path = temp.path().join("note.md");
        let key = key_for(&path);
        std::fs::create_dir_all(snapshot_dir(&dirs)).unwrap();
        let stray = snapshot_dir(&dirs).join(format!("{key}-broken.json"));
        std::fs::write(&stray, b"not json").unwrap();
        assert!(list(&dirs, &path).unwrap().is_empty(), "a broken copy is never shown");
        prune(&snapshot_dir(&dirs), &key).unwrap();
        assert!(!stray.exists(), "a broken copy is pruned on the next pass");
    }

    #[test]
    fn keys_are_stable_and_separate_similar_paths() {
        assert_eq!(key_for(Path::new("/notes/a.md")), key_for(Path::new("/notes/a.md")));
        assert_ne!(key_for(Path::new("/notes/a.md")), key_for(Path::new("/notes/b.md")));
    }
}
