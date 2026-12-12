//! Workspace task inbox: pure aggregation of task items across documents (OI-202).
//!
//! Builds one flat, ordered list of every task checkbox in a set of parsed
//! documents. The aggregation reuses [`crate::tasks::candidates_for_block`] so
//! each item's `source` is the very same three bytes the live task handler
//! toggles, and `checked`/`text` agree with the renderer's accessible checkbox.
//!
//! This module is deliberately inert: no file I/O, no window or UI state, no
//! global state and no i18n. Callers own the documents and the paths, and the
//! orchestrator decides how to display the result and how to jump/toggle an
//! item through the existing `crate::tasks` handler.

use std::ops::Range;
use std::path::{Path, PathBuf};

use lmdv_core::DocumentId;
use lmdv_md::MdDoc;

/// One task item in the workspace inbox.
///
/// `source` is the exact byte range of the `[ ]`/`[x]` marker in the parsed
/// document's LF source (three bytes, starting at `[`). It is deliberately the
/// marker rather than the whole list item so a caller can hand it to the
/// existing task handler to jump to and toggle the checkbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskInboxItem {
    /// The document the task belongs to.
    pub doc: DocumentId,
    /// The path the document was opened from.
    pub path: PathBuf,
    /// The key of the top-level block holding the task (`b0`, `b1`, …), as
    /// produced by [`MdDoc::block_key`]. Together with `source` this identifies
    /// the task to the existing `crate::tasks` machinery.
    pub block_key: String,
    /// The exact bytes of the task marker in the LF source.
    pub source: Range<usize>,
    /// The task's own text, computed exactly like the renderer's accessible
    /// checkbox label (objects/formulas excluded, normalised whitespace,
    /// capped at 120 characters).
    pub text: String,
    /// Whether the source marker is checked.
    pub checked: bool,
}

/// Collects every task item from `docs`, sorted by document then source offset.
///
/// The stable sort uses [`DocumentId`] first and the marker's source offset
/// within that document second, so the result does not depend on the order the
/// caller supplied the documents in. Ties keep the caller's order. Source-order
/// sorting also keeps nested and footnote tasks in the right place.
///
/// [`crate::tasks::locate_marker`] is not used here: it resolves an already
/// known `lmdv_render::TaskRef` to a marker, whereas this module enumerates
/// tasks from a parsed document and needs no renderer state.
pub fn collect<'a>(docs: impl IntoIterator<Item = (DocumentId, &'a Path, &'a MdDoc)>) -> Vec<TaskInboxItem> {
    let mut out = Vec::new();

    for (doc, path, model) in docs {
        for span in &model.block_spans {
            let key = span.key.as_str();
            for candidate in crate::tasks::candidates_for_block(model, key) {
                out.push(TaskInboxItem {
                    doc,
                    path: path.to_path_buf(),
                    block_key: key.to_owned(),
                    source: candidate.marker,
                    text: candidate.label,
                    checked: candidate.checked,
                });
            }
        }
    }

    // `sort_by` is stable: ties keep the caller's order. Sorting by the document
    // id rather than iterator position makes the result independent of how the
    // caller enumerated the documents.
    out.sort_by_key(|item| (item.doc, item.source.start));
    out
}
