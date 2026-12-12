//! OI-202: pure workspace task inbox aggregation tests.
//!
//! No window, no file I/O and no Rune: documents are parsed in memory and the
//! paths are borrowed strings, exactly the inputs `collect` accepts.

use std::path::Path;

use lmdv_core::DocumentId;
use lmdv_md::MdDoc;

use super::{TaskInboxItem, collect};

fn parsed(source: &str) -> MdDoc {
    lmdv_md::parse(source)
}

fn labels(items: &[TaskInboxItem]) -> Vec<&str> {
    items.iter().map(|item| item.text.as_str()).collect()
}

#[test]
fn no_documents_means_no_items() {
    let empty: Vec<(DocumentId, &Path, &MdDoc)> = Vec::new();
    assert!(collect(empty).is_empty());
}

#[test]
fn a_document_without_tasks_contributes_nothing() {
    let model = parsed("# Heading\n\nJust prose.\n");
    let items = collect([(DocumentId(1), Path::new("plain.md"), &model)]);
    assert!(items.is_empty());
}

#[test]
fn markers_point_at_the_exact_checkbox_bytes() {
    let source = "- [ ] first task\n- [x] second task\n";
    let model = parsed(source);
    let items = collect([(DocumentId(1), Path::new("tasks.md"), &model)]);

    assert_eq!(items.len(), 2);
    assert_eq!(&model.source[items[0].source.clone()], "[ ]");
    assert_eq!(&model.source[items[1].source.clone()], "[x]");
    // The range covers exactly the three marker bytes, starting at the `[`.
    for item in &items {
        assert_eq!(item.source.end - item.source.start, 3);
        assert_eq!(source.as_bytes()[item.source.start], b'[');
        assert_eq!(&source[item.source.clone()], &model.source[item.source.clone()]);
    }
}

#[test]
fn checked_and_unchecked_are_preserved() {
    let model = parsed("- [ ] open\n- [x] done\n- [ ] also open\n");
    let items = collect([(DocumentId(2), Path::new("mixed.md"), &model)]);
    assert_eq!(items.iter().map(|item| item.checked).collect::<Vec<_>>(), [false, true, false]);
    assert_eq!(labels(&items), ["open", "done", "also open"]);
    assert_eq!(items.iter().map(|item| item.doc).collect::<Vec<_>>(), [DocumentId(2); 3]);
    assert!(items.iter().all(|item| item.path.as_path() == Path::new("mixed.md")));
}

#[test]
fn nested_and_quoted_tasks_keep_source_order() {
    let model = parsed("- [ ] parent\n  - [x] child\n\n> - [ ] quoted\n");
    let items = collect([(DocumentId(3), Path::new("nested.md"), &model)]);
    assert_eq!(labels(&items), ["parent", "child", "quoted"]);
    assert!(items.windows(2).all(|pair| pair[0].source.start < pair[1].source.start));
    for item in &items {
        let marker = &model.source[item.source.clone()];
        assert!(marker == "[ ]" || marker == "[x]", "unexpected marker {marker:?}");
    }
}

#[test]
fn items_are_ordered_by_document_id_then_source_offset() {
    // Documents are supplied in reverse id order, and the lower-id document's
    // labels run a2, a1 so text order differs from source order too.
    let low = parsed("- [x] a2\n\n- [ ] a1\n");
    let high = parsed("- [ ] b1\n- [x] b2\n");

    let items = collect([(DocumentId(9), Path::new("high.md"), &high), (DocumentId(4), Path::new("low.md"), &low)]);

    // Document order follows the id, not the iterator position.
    assert_eq!(
        items.iter().map(|item| item.doc).collect::<Vec<_>>(),
        [DocumentId(4), DocumentId(4), DocumentId(9), DocumentId(9)]
    );
    assert_eq!(labels(&items), ["a2", "a1", "b1", "b2"]);
    assert_eq!(items[0].path.as_path(), Path::new("low.md"));
    assert_eq!(items[2].path.as_path(), Path::new("high.md"));

    // Within each document the marker offsets are strictly increasing.
    assert!(items[..2].windows(2).all(|pair| pair[0].source.start < pair[1].source.start));
    assert!(items[2..].windows(2).all(|pair| pair[0].source.start < pair[1].source.start));
    assert_eq!(&low.source[items[0].source.clone()], "[x]");
    assert_eq!(&high.source[items[2].source.clone()], "[ ]");
}

#[test]
fn items_carry_the_block_key_of_their_top_level_block() {
    let model = parsed("# Title\n\n- [ ] one\n\n1. [x] two\n");
    let items = collect([(DocumentId(5), Path::new("keys.md"), &model)]);
    assert_eq!(labels(&items), ["one", "two"]);
    assert_eq!(items.iter().map(|item| item.block_key.as_str()).collect::<Vec<_>>(), ["b1", "b2"]);
}
