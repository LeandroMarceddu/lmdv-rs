//! Unit tests for the pure full-text search (OI-208).
//!
//! These exercise the public `search` function only; they do not build a window,
//! mount a view or touch the filesystem. All documents come from
//! `lmdv_md::parse`, and expectations are byte offsets into the parsed source.

use std::path::Path;

use lmdv_core::DocumentId;

use crate::content_search::{search, search_any};

#[test]
fn case_insensitive_hits_point_at_the_exact_source_bytes() {
    let source = "# Akeneo\n\nAkeneo and akeneo.\n";
    let doc = lmdv_md::parse(source);

    let hits = search([(DocumentId(7), Path::new("a.md"), &doc)], "AKENEO", 0);

    assert_eq!(hits.len(), 3, "heading and two prose occurrences: {hits:?}");
    assert_eq!(hits.iter().map(|hit| hit.source.clone()).collect::<Vec<_>>(), vec![2..8, 10..16, 21..27]);
    assert_eq!(hits.iter().map(|hit| hit.line).collect::<Vec<_>>(), vec![1, 3, 3], "1-based lines");
    for hit in &hits {
        assert_eq!(doc.source[hit.source.clone()].to_ascii_lowercase(), "akeneo");
        assert_eq!(hit.doc, DocumentId(7));
        assert_eq!(hit.path.as_path(), Path::new("a.md"));
        assert!(hit.snippet.contains(&doc.source[hit.source.clone()]), "the snippet keeps the matched text intact");
    }
}

#[test]
fn searches_heading_prose_and_code_but_not_markers_or_link_targets() {
    let source = "# Akeneo\n\n[**Akeneo**](https://example.com/secret)\n\n```rust\nlet akeneo = 1;\n```\n";
    let doc = lmdv_md::parse(source);
    let docs = [(DocumentId(1), Path::new("p.md"), &doc)];

    let hits = search(docs, "akeneo", 0);
    assert_eq!(hits.len(), 3, "heading, link text and code body: {hits:?}");
    for hit in &hits {
        assert_eq!(doc.source[hit.source.clone()].to_ascii_lowercase(), "akeneo");
    }

    assert!(search(docs, "secret", 0).is_empty(), "a link destination is not drawn text");
    assert!(search(docs, "```", 0).is_empty(), "fence markers are not drawn text");
    assert!(search(docs, "rust", 0).is_empty(), "the fence info string is not drawn text");
}

#[test]
fn orders_by_document_then_source_offset_independent_of_input_order() {
    let first = lmdv_md::parse("alpha alpha\n");
    let middle = lmdv_md::parse("beta\n");
    let last = lmdv_md::parse("alpha\n");

    let ordered = search(
        [
            (DocumentId(2), Path::new("b.md"), &first),
            (DocumentId(1), Path::new("a.md"), &middle),
            (DocumentId(3), Path::new("c.md"), &last),
        ],
        "alpha",
        0,
    );
    assert_eq!(ordered.len(), 3);
    assert_eq!(ordered.iter().map(|hit| hit.doc.0).collect::<Vec<_>>(), vec![2, 2, 3]);
    assert_eq!(
        ordered.iter().map(|hit| hit.path.as_path()).collect::<Vec<_>>(),
        vec![Path::new("b.md"), Path::new("b.md"), Path::new("c.md")]
    );
    assert_eq!(ordered[0].source, 0..5);
    assert_eq!(ordered[1].source, 6..11);
    assert_eq!(ordered[2].source, 0..5);

    let reversed = search(
        [
            (DocumentId(3), Path::new("c.md"), &last),
            (DocumentId(1), Path::new("a.md"), &middle),
            (DocumentId(2), Path::new("b.md"), &first),
        ],
        "alpha",
        0,
    );
    assert_eq!(reversed, ordered, "the input order does not change the result");
}

#[test]
fn empty_and_whitespace_queries_return_nothing() {
    let doc = lmdv_md::parse("alpha alpha\n");
    assert!(search([(DocumentId(1), Path::new("a.md"), &doc)], "", 0).is_empty());
    assert!(search([(DocumentId(1), Path::new("a.md"), &doc)], "   ", 0).is_empty());
    assert!(search([(DocumentId(1), Path::new("a.md"), &doc)], " \t\n ", 0).is_empty());
}

#[test]
fn max_hits_caps_results_and_zero_means_unlimited() {
    let one = lmdv_md::parse("alpha alpha alpha\n");
    let two = lmdv_md::parse("alpha\n");

    let all = search([(DocumentId(1), Path::new("a.md"), &one), (DocumentId(2), Path::new("b.md"), &two)], "alpha", 0);
    assert_eq!(all.len(), 4);
    assert_eq!(
        search([(DocumentId(1), Path::new("a.md"), &one), (DocumentId(2), Path::new("b.md"), &two),], "alpha", 2,),
        all[..2].to_vec(),
        "the cap keeps the first hits in sorted order"
    );
    assert_eq!(
        search([(DocumentId(1), Path::new("a.md"), &one), (DocumentId(2), Path::new("b.md"), &two),], "alpha", 1,),
        all[..1].to_vec()
    );
    assert_eq!(
        search([(DocumentId(1), Path::new("a.md"), &one), (DocumentId(2), Path::new("b.md"), &two),], "alpha", 10,),
        all,
        "a cap above the total keeps every hit"
    );
}

#[test]
fn snippet_is_a_short_excerpt_that_keeps_the_match_intact() {
    let prefix = "word ".repeat(20);
    let suffix = " tail".repeat(20);
    let source = format!("{prefix}needle{suffix}\n");
    let doc = lmdv_md::parse(&source);

    let hits = search([(DocumentId(1), Path::new("a.md"), &doc)], "needle", 0);
    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    assert_eq!(&doc.source[hit.source.clone()], "needle");
    assert!(hit.snippet.contains("needle"), "the match is intact");
    assert!(hit.snippet.contains("word") && hit.snippet.contains("tail"), "some context on both sides");
    assert!(!hit.snippet.contains(prefix.as_str()), "the excerpt is shorter than the whole prefix");
    assert!(hit.snippet.len() < source.len(), "the excerpt is shorter than the document");
}

#[test]
fn snippet_respects_utf8_boundaries() {
    let source = "héllo wörld needle café\n";
    let doc = lmdv_md::parse(source);

    let hits = search([(DocumentId(1), Path::new("u.md"), &doc)], "needle", 0);
    assert_eq!(hits.len(), 1);
    assert_eq!(&doc.source[hits[0].source.clone()], "needle");
    assert!(hits[0].snippet.contains("needle"), "no panic on a multibyte source");
}

#[test]
fn an_untitled_document_is_searchable_by_id_without_a_path() {
    let pasted = lmdv_md::parse("# Akeneo\n\nAkeneo in the clipboard.\n");
    let hits = search_any([(DocumentId(42), None, &pasted)], "AKENEO", 0);

    assert_eq!(hits.len(), 2, "the heading and the prose match case-insensitively");
    for hit in &hits {
        assert_eq!(hit.doc, DocumentId(42), "the stable document id identifies the hit");
        assert!(hit.path.as_os_str().is_empty(), "an untitled hit has no path");
        assert_eq!(hit.path_opt, None, "no path is distinguishable from a file hit");
        assert!(hit.snippet.contains(&pasted.source[hit.source.clone()]), "the snippet keeps the match");
    }
    assert_eq!(hits.iter().map(|hit| hit.line).collect::<Vec<_>>(), vec![1, 3]);
}

#[test]
fn search_any_keeps_file_hits_mixed_with_untitled_ones_and_the_cap() {
    let file = lmdv_md::parse("Akeneo on disk.\n");
    let pasted = lmdv_md::parse("Akeneo pasted.\nAkeneo again.\n");

    let all =
        search_any([(DocumentId(9), Some(Path::new("z.md")), &file), (DocumentId(2), None, &pasted)], "akeneo", 0);
    assert_eq!(all.len(), 3);
    assert_eq!(all.iter().map(|hit| hit.doc.0).collect::<Vec<_>>(), vec![2, 2, 9]);
    assert_eq!(all[0].path_opt, None);
    assert_eq!(all[2].path_opt.as_deref(), Some(Path::new("z.md")));
    assert_eq!(all[2].path.as_path(), Path::new("z.md"));

    let capped =
        search_any([(DocumentId(9), Some(Path::new("z.md")), &file), (DocumentId(2), None, &pasted)], "akeneo", 2);
    assert_eq!(capped, all[..2].to_vec(), "the cap keeps the first hits in sorted order");
}

#[test]
fn search_delegates_to_search_any_with_a_path() {
    let doc = lmdv_md::parse("Akeneo here.\n");
    let expected = search([(DocumentId(3), Path::new("a.md"), &doc)], "akeneo", 0);
    let actual = search_any([(DocumentId(3), Some(Path::new("a.md")), &doc)], "akeneo", 0);
    assert_eq!(actual, expected, "the file-backed entry point keeps its output");
    assert_eq!(actual[0].path_opt.as_deref(), Some(Path::new("a.md")));
}
