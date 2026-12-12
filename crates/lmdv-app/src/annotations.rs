//! In-memory annotation state (OI-213).
//!
//! One map keyed by document path holds the sidecar's annotations while a
//! document is open. This type is pure: it performs no I/O and touches no Rune
//! state. Loading and saving the sidecar is an `lmdv-io` job owned by the
//! orchestrator's wiring; a loaded `AnnotationFile` reaches here through
//! [`Annotations::replace`] and edits leave through a snapshot.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use lmdv_io::annotations::Annotation;

/// Annotations grouped by document path.
#[derive(Clone, Debug, Default)]
pub struct Annotations {
    by_document: HashMap<PathBuf, Vec<Annotation>>,
}

impl Annotations {
    /// Replaces every annotation for `document` with `items`.
    ///
    /// This is what a freshly loaded sidecar uses: the in-memory view becomes
    /// exactly what is on disk, including an empty sidecar.
    pub fn replace(&mut self, document: &Path, items: Vec<Annotation>) {
        self.by_document.insert(document.to_path_buf(), items);
    }

    /// Adds one annotation, keyed by its `document` field.
    ///
    /// An annotation is identified by `(block_key, range)` within a document,
    /// matching [`Annotations::remove`]: adding the same spot again replaces its
    /// note instead of stacking duplicates. A different range on the same block
    /// is a separate annotation.
    pub fn add(&mut self, item: Annotation) {
        let items = self.by_document.entry(PathBuf::from(&item.document)).or_default();
        if let Some(existing) =
            items.iter_mut().find(|existing| existing.block_key == item.block_key && existing.range == item.range)
        {
            *existing = item;
        } else {
            items.push(item);
        }
    }

    /// Removes the annotation at `(document, block_key, range)`.
    ///
    /// Other blocks, ranges and documents are untouched. The document's entry
    /// is dropped once no annotations remain for it.
    #[allow(dead_code)] // kept for a future annotation-delete UI
    pub fn remove(&mut self, document: &Path, block_key: &str, range: Range<usize>) {
        let Some(items) = self.by_document.get_mut(document) else {
            return;
        };
        items.retain(|item| item.block_key != block_key || item.range != range);
        if items.is_empty() {
            self.by_document.remove(document);
        }
    }

    /// The annotations for `document` in insertion order, or an empty vector.
    pub fn for_document(&self, document: &Path) -> Vec<&Annotation> {
        self.by_document.get(document).map_or_else(Vec::new, |items| items.iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn annotation(document: &str, block: &str, start: usize, end: usize, note: &str) -> Annotation {
        Annotation {
            document: document.to_owned(),
            block_key: block.to_owned(),
            range: start..end,
            note: note.to_owned(),
        }
    }

    #[test]
    fn a_fresh_state_has_no_annotations() {
        let state = Annotations::default();
        assert!(state.for_document(Path::new("/notes/a.md")).is_empty());
    }

    #[test]
    fn replace_sets_exactly_the_loaded_items() {
        let mut state = Annotations::default();
        let doc = Path::new("/notes/a.md");
        state.replace(doc, vec![annotation("/notes/a.md", "b1", 0, 4, "loaded")]);
        assert_eq!(state.for_document(doc).len(), 1);
        assert_eq!(state.for_document(doc)[0].note, "loaded");

        state.replace(doc, Vec::new());
        assert!(state.for_document(doc).is_empty(), "an empty sidecar clears the view");
    }

    #[test]
    fn add_groups_by_the_item_document_and_keeps_insertion_order() {
        let mut state = Annotations::default();
        state.add(annotation("/notes/a.md", "b1", 0, 4, "one"));
        state.add(annotation("/notes/b.md", "b2", 8, 12, "other doc"));
        state.add(annotation("/notes/a.md", "b1", 20, 24, "two"));

        let a = state.for_document(Path::new("/notes/a.md"));
        assert_eq!(a.iter().map(|item| item.note.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(a[0].range, 0..4);
        assert_eq!(a[1].range, 20..24);
        assert_eq!(state.for_document(Path::new("/notes/b.md")).len(), 1);
    }

    #[test]
    fn adding_the_same_spot_replaces_its_note_instead_of_stacking() {
        let mut state = Annotations::default();
        state.add(annotation("/notes/a.md", "b1", 0, 4, "old"));
        state.add(annotation("/notes/a.md", "b1", 0, 4, "new"));

        let items = state.for_document(Path::new("/notes/a.md"));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].note, "new");
    }

    #[test]
    fn remove_targets_one_spot_in_one_document() {
        let mut state = Annotations::default();
        let a = Path::new("/notes/a.md");
        let b = Path::new("/notes/b.md");
        state.add(annotation("/notes/a.md", "b1", 0, 4, "one"));
        state.add(annotation("/notes/a.md", "b1", 8, 12, "two"));
        state.add(annotation("/notes/a.md", "b2", 0, 4, "same range, other block"));
        state.add(annotation("/notes/b.md", "b1", 0, 4, "other doc"));

        state.remove(a, "b1", 0..4);

        let items = state.for_document(a);
        assert_eq!(items.len(), 2, "only the exact block and range went away");
        assert!(items.iter().all(|item| !(item.block_key == "b1" && item.range.start == 0 && item.range.end == 4)));
        assert_eq!(state.for_document(b).len(), 1, "a sibling document is untouched");
    }

    #[test]
    fn removing_an_unknown_spot_is_a_no_op() {
        let mut state = Annotations::default();
        state.add(annotation("/notes/a.md", "b1", 0, 4, "kept"));
        state.remove(Path::new("/notes/a.md"), "b1", 8..12);
        state.remove(Path::new("/notes/missing.md"), "b1", 0..4);
        assert_eq!(state.for_document(Path::new("/notes/a.md")).len(), 1);
    }

    #[test]
    fn removing_the_last_annotation_forgets_the_document() {
        let mut state = Annotations::default();
        state.add(annotation("/notes/a.md", "b1", 0, 4, "only"));
        state.remove(Path::new("/notes/a.md"), "b1", 0..4);
        assert!(state.for_document(Path::new("/notes/a.md")).is_empty());
    }

    #[test]
    fn cloning_gives_an_independent_state() {
        let mut state = Annotations::default();
        state.add(annotation("/notes/a.md", "b1", 0, 4, "one"));
        let mut copy = state.clone();
        copy.add(annotation("/notes/a.md", "b1", 8, 12, "copy only"));

        assert_eq!(state.for_document(Path::new("/notes/a.md")).len(), 1);
        assert_eq!(copy.for_document(Path::new("/notes/a.md")).len(), 2);
    }
}
