//! Filesystem half of Markdown diagnostics (OI-223).
//!
//! The pure findings engine lives in `lmdv-app::diagnostics`; this module only
//! gathers the small, bounded inventory it needs. A worker calls [`inventory`]
//! on the document's folder and hands the plain `(relative path, byte size)`
//! pairs back, so no handler or view ever walks a directory.

use std::io;
use std::path::Path;

use walkdir::WalkDir;

/// Deepest folder level scanned below the document folder.
const MAX_DEPTH: usize = 4;
/// Hard ceiling on inventory entries, so a huge folder cannot freeze a job.
const MAX_FILES: usize = 5_000;

/// Folders that are never part of a document's assets.
fn skipped(name: &str) -> bool {
    name.starts_with('.')
        || matches!(name, "node_modules" | "target" | "vendor" | "build" | "dist" | "__pycache__" | "venv" | ".git")
}

/// Lists the regular files under `root` as `(slash-separated relative path, size)`.
///
/// `root` should be the document's parent folder. A missing or unreadable root
/// is an empty inventory rather than an error: a pasted document has no folder,
/// and its pure diagnostics still apply. Paths use `/` on every platform so the
/// findings engine can compare them with Markdown destinations verbatim.
pub fn inventory(root: &Path) -> Result<Vec<(String, u64)>, io::Error> {
    let mut files = Vec::new();
    let walker = WalkDir::new(root).max_depth(MAX_DEPTH).follow_links(false).into_iter();
    for entry in walker {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue, // an unreadable child is simply not inventoried
        };
        if entry.file_type().is_dir() {
            // Children of skipped folders are filtered by the ancestor check
            // on their relative path below.
            continue;
        }
        if !entry.file_type().is_file() || files.len() >= MAX_FILES {
            continue;
        }
        let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
        let text = relative.to_string_lossy().replace('\\', "/");
        if text.split('/').any(skipped) {
            continue;
        }
        let size = entry.metadata().map_or(0, |meta| meta.len());
        files.push((text, size));
    }
    files.sort();
    files.dedup();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_is_relative_sorted_and_bounded_to_files() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("note.md"), b"# Note\n").unwrap();
        std::fs::write(root.join("assets/pic.png"), b"png").unwrap();
        std::fs::write(root.join(".hidden/secret.md"), b"no").unwrap();
        std::fs::write(root.join("node_modules/dep.md"), b"no").unwrap();

        let files = inventory(root).unwrap();
        assert_eq!(files, vec![("assets/pic.png".to_owned(), 3), ("note.md".to_owned(), 7)]);
    }

    #[test]
    fn a_missing_root_is_an_empty_inventory() {
        let temp = tempfile::TempDir::new().unwrap();
        assert!(inventory(&temp.path().join("gone")).unwrap().is_empty());
    }
}
