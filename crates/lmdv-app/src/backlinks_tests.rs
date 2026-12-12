//! OI-207: the pure backlink index. These tests parse small documents in
//! memory; no file is read and no job is posted.

use std::path::Path;

use lmdv_core::DocumentId;
use lmdv_md::parse;

use super::{Backlink, BacklinkIndex};

const A: DocumentId = DocumentId(1);
const B: DocumentId = DocumentId(2);

#[test]
fn a_relative_markdown_link_indexes_against_the_linking_document() {
    let from_path = Path::new("/docs/notes/index.md");
    let source = "Before [the target](./target.md) after.\n";
    let doc = parse(source);
    let index = BacklinkIndex::build([(A, from_path, &doc)]);

    let hits = index.for_target(Path::new("/docs/notes/target.md"), &[]);
    assert_eq!(hits.len(), 1, "the link resolves inside the linking file's folder");
    let start = source.find("the target").expect("the label");
    assert_eq!(
        hits[0],
        &Backlink {
            from_doc: A,
            from_path: from_path.to_path_buf(),
            target: "./target.md".to_owned(),
            source: start..start + "the target".len(),
        }
    );
}

#[test]
fn a_wiki_link_matches_the_target_name_and_is_not_a_toc_marker() {
    let from_path = Path::new("/docs/notes/index.md");
    let source = "See [[Wiki Target]] and [[TOC]] here.\n";
    let doc = parse(source);
    let index = BacklinkIndex::build([(A, from_path, &doc)]);

    let aliases = vec!["Wiki Target".to_owned()];
    let hits = index.for_target(Path::new("/docs/notes/Wiki Target.md"), &aliases);
    assert_eq!(hits.len(), 1, "[[TOC]] is the table-of-contents marker, not a link");
    assert_eq!(hits[0].target, "[[Wiki Target]]");
    let start = source.find("[[Wiki Target]]").expect("the wiki spelling");
    assert_eq!(hits[0].source, start..start + "[[Wiki Target]]".len());

    // The bare name also resolves as a path relative to the linking document,
    // so a caller that passes no aliases still finds an extensionless spelling.
    let plain = "See [[sibling]] here.\n";
    let doc = parse(plain);
    let index = BacklinkIndex::build([(A, from_path, &doc)]);
    assert_eq!(index.for_target(Path::new("/docs/notes/sibling"), &[]).len(), 1);
}

#[test]
fn path_comparison_is_case_sensitive() {
    let source = "[mixed](Target.md)\n";
    let doc = parse(source);
    let index = BacklinkIndex::build([(A, Path::new("/docs/index.md"), &doc)]);

    assert_eq!(index.for_target(Path::new("/docs/Target.md"), &[]).len(), 1);
    assert_eq!(index.for_target(Path::new("/docs/target.md"), &[]).len(), 0);
    assert_eq!(index.for_target(Path::new("/docs/TARGET.md"), &[]).len(), 0);
}

#[test]
fn query_and_fragment_are_stripped_but_the_target_keeps_the_written_spelling() {
    let source = "[a](./target.md?raw=1#section)\n[b](./target.md#other)\n[c](./target.md?x=2)\n";
    let doc = parse(source);
    let index = BacklinkIndex::build([(A, Path::new("/docs/index.md"), &doc)]);

    let hits = index.for_target(Path::new("/docs/target.md"), &[]);
    let targets: Vec<&str> = hits.iter().map(|hit| hit.target.as_str()).collect();
    assert_eq!(targets, ["./target.md?raw=1#section", "./target.md#other", "./target.md?x=2"]);
}

#[test]
fn several_documents_contribute_backlinks_in_build_order() {
    let first_path = Path::new("/docs/a.md");
    let second_path = Path::new("/docs/sub/b.md");
    let first_source = "[one](target.md)\n";
    let second_source = "[two](../target.md)\n";
    let first = parse(first_source);
    let second = parse(second_source);
    let index = BacklinkIndex::build([(A, first_path, &first), (B, second_path, &second)]);

    let hits = index.for_target(Path::new("/docs/target.md"), &[]);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].from_doc, A);
    assert_eq!(hits[1].from_doc, B);
    assert_eq!(&first_source[hits[0].source.clone()], "one");
    assert_eq!(&second_source[hits[1].source.clone()], "two");
}

#[test]
fn percent_escapes_and_parent_folds_are_normalized() {
    let source = "[space](./dir/../my%20target.md)\n";
    let doc = parse(source);
    let index = BacklinkIndex::build([(A, Path::new("/docs/index.md"), &doc)]);

    let hits = index.for_target(Path::new("/docs/my target.md"), &[]);
    assert_eq!(hits.len(), 1, "one percent layer is decoded and .. is folded lexically");
    assert_eq!(hits[0].target, "./dir/../my%20target.md");
}

#[test]
fn wiki_links_inside_code_regions_are_not_indexed() {
    let source = concat!(
        "Prose [[inside]] here.\n",
        "\n",
        "```md\n",
        "[[inside]]\n",
        "```\n",
        "\n",
        "~~~txt\n",
        "[[inside]]\n",
        "~~~\n",
        "\n",
        "    [[inside]]\n",
    );
    let doc = parse(source);
    let index = BacklinkIndex::build([(A, Path::new("/docs/index.md"), &doc)]);

    let hits = index.for_target(Path::new("/docs/inside"), &[]);
    assert_eq!(hits.len(), 1, "only the prose spelling is a link; fences and indented code are literal");
    let start = source.find("[[inside]]").expect("the first, prose spelling");
    assert_eq!(hits[0].source, start..start + "[[inside]]".len());
}

#[test]
fn an_empty_or_unrelated_index_has_no_backlinks() {
    let empty = BacklinkIndex::build(std::iter::empty::<(DocumentId, &'static Path, &'static lmdv_md::MdDoc)>());
    assert!(empty.for_target(Path::new("/docs/any.md"), &[]).is_empty());

    let source = "Nothing links here.\n";
    let doc = parse(source);
    let index = BacklinkIndex::build([(A, Path::new("/docs/a.md"), &doc)]);
    assert!(index.for_target(Path::new("/docs/any.md"), &[]).is_empty());
}
