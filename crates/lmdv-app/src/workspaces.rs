//! Pure data model for named session workspaces (OI-210).
//!
//! A workspace is a saved set of document paths. This module knows nothing
//! about windows, tabs or the live session store: it only defines the on-disk
//! shape so the store writer and the palette commands can share one model.
//! There is no I/O here — paths are kept exactly as they are given.
//!
//! Files written by this version carry `schema = 1`. Deserialization stays
//! tolerant of older files (`schema = 0`, or even a missing schema field), so
//! an existing install never loses its workspaces; the next [`upsert`]
//! normalizes the schema to 1.

use std::path::PathBuf;

/// The schema written whenever an entry is created or replaced.
const SCHEMA: u32 = 1;

/// One saved set of open documents.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Workspace {
    pub name: String,
    pub paths: Vec<PathBuf>,
}

/// The whole workspace file.
///
/// `schema` is 0 in files written before workspaces were versioned. Reading
/// such a file is supported; a later [`upsert`] brings it up to schema 1.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceFile {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
}

/// Whether two names refer to the same workspace.
///
/// Comparison trims both sides and ignores case. Stored names are already
/// trimmed by [`upsert`], but files written by older versions may not be, so
/// the lookup helpers are forgiving too.
fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Adds or replaces the workspace called `name`.
///
/// The name is trimmed; an empty name or one containing a newline (internal
/// `\n` or `\r`) is rejected and leaves `file` untouched. A name that matches
/// an existing one after trimming and case folding replaces that entry in
/// place, so names stay unique case-insensitively. Paths are stored verbatim:
/// no existence check, no absolute path, no normalization. Every actual change
/// marks the file with schema 1.
pub fn upsert(file: &mut WorkspaceFile, name: impl Into<String>, paths: Vec<PathBuf>) {
    let name = name.into().trim().to_owned();
    if name.is_empty() || name.contains('\n') || name.contains('\r') {
        return;
    }
    let workspace = Workspace { name, paths };
    match file.workspaces.iter_mut().find(|existing| same_name(&existing.name, &workspace.name)) {
        Some(existing) => *existing = workspace,
        None => file.workspaces.push(workspace),
    }
    file.schema = SCHEMA;
}

/// Removes the workspace called `name`, returning whether one was removed.
///
/// Matching uses the same trimmed, case-insensitive comparison as [`upsert`].
pub fn remove(file: &mut WorkspaceFile, name: &str) -> bool {
    let Some(index) = file.workspaces.iter().position(|workspace| same_name(&workspace.name, name)) else {
        return false;
    };
    file.workspaces.remove(index);
    true
}

/// Finds a workspace by name using the same trimmed, case-insensitive match.
pub fn find<'a>(file: &'a WorkspaceFile, name: &str) -> Option<&'a Workspace> {
    file.workspaces.iter().find(|workspace| same_name(&workspace.name, name))
}

/// The stored names, in insertion order. Replacing an entry keeps its place.
pub fn names(file: &WorkspaceFile) -> Vec<String> {
    file.workspaces.iter().map(|workspace| workspace.name.clone()).collect()
}
