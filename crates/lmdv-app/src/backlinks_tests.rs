//! OI-207: the pure backlink index. These tests parse small documents in
//! memory; no file is read and no job is posted.

use std::path::Path;

use lmdv_core::DocumentId;
use lmdv_md::parse;

use super::{Backlink, BacklinkIndex};
use crate::backlinks::{rewrite_links_for_move, rewrite_moved_document_links};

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

// ---- OI-244: rename/move link rewriting edge cases ------------------------

#[test]
fn html_hrefs_rewrite_incoming_relative_links_and_preserve_formatting() {
    let source = concat!(
        "<a href=\"./target.md\">double</a>\n",
        "<a href='./target.md?raw=1#part'>single</a>\n",
        "<a HREF=sub/../target.md#top>unquoted</a>\n",
        "<a class=\"x\" title=\"a > b\" data-href='./target.md' href = \"./target.md\">order</a>\n",
        "<a href=\"https://example.com/target.md\">external</a>\n",
        "<a href=\"javascript:alert('./target.md')\">script</a>\n",
        "<a href=\"file:///docs/target.md\">file</a>\n",
        "<a href=\"/docs/target.md\">absolute</a>\n",
        "<a href=\"//example.com/target.md\">scheme relative</a>\n",
        "<a href=\"#target.md\">fragment</a>\n",
        "<div href=\"./target.md\">other</div>\n",
        "<link href=\"./target.md\">\n",
        "text href=\"./target.md\"\n",
        "<script>const tag = '<a href=\"./target.md\">x</a>';</script>\n",
        "<!-- <a href=\"./target.md\">commented</a> -->\n\n",
        "`<a href=\"./target.md\">inline code</a>`\n\n",
        "```html\n<a href=\"./target.md\">fenced</a>\n```\n\n",
        "    <a href=\"./target.md\">indented</a>\n",
    );
    let rewrite = rewrite_links_for_move(
        source,
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &[],
    );
    assert_eq!(rewrite.replacements, 4, "{}", rewrite.text);
    assert!(rewrite.text.contains("<a href=\"./renamed.md\">double</a>"));
    assert!(rewrite.text.contains("<a href='./renamed.md?raw=1#part'>single</a>"));
    assert!(rewrite.text.contains("<a HREF=renamed.md#top>unquoted</a>"));
    assert!(
        rewrite
            .text
            .contains("<a class=\"x\" title=\"a > b\" data-href='./target.md' href = \"./renamed.md\">order</a>")
    );
    assert!(rewrite.text.contains("href=\"https://example.com/target.md\""));
    assert!(rewrite.text.contains("href=\"javascript:alert('./target.md')\""));
    assert!(rewrite.text.contains("href=\"file:///docs/target.md\""));
    assert!(rewrite.text.contains("<a href=\"/docs/target.md\">absolute</a>"));
    assert!(rewrite.text.contains("<a href=\"//example.com/target.md\">"));
    assert!(rewrite.text.contains("<a href=\"#target.md\">fragment</a>"));
    assert!(rewrite.text.contains("<div href=\"./target.md\">other</div>"));
    assert!(rewrite.text.contains("<link href=\"./target.md\">"));
    assert!(rewrite.text.contains("text href=\"./target.md\""));
    assert!(rewrite.text.contains("<script>const tag = '<a href=\"./target.md\">x</a>';</script>"));
    assert!(rewrite.text.contains("<!-- <a href=\"./target.md\">commented</a> -->"));
    assert!(rewrite.text.contains("`<a href=\"./target.md\">inline code</a>`"));
    assert!(rewrite.text.contains("```html\n<a href=\"./target.md\">fenced</a>\n```"));
    assert!(rewrite.text.contains("    <a href=\"./target.md\">indented</a>"));
}

#[test]
fn html_href_rewrites_preserve_encoding_query_fragment_and_whitespace() {
    let source = "<a href=\"./my%20target.md?x=1#frag\">x</a>\n\
                  <a href = \" ./my%20target.md \" >y</a>\n";
    let rewrite = rewrite_links_for_move(
        source,
        Path::new("/docs/index.md"),
        Path::new("/docs/my target.md"),
        Path::new("/docs/new name.md"),
        &[],
    );
    assert_eq!(rewrite.replacements, 2, "{}", rewrite.text);
    assert!(rewrite.text.contains("<a href=\"./new%20name.md?x=1#frag\">x</a>"));
    assert!(rewrite.text.contains("<a href = \" ./new%20name.md \" >y</a>"));
}

#[test]
fn html_hrefs_in_moved_document_are_rebased_and_self_links_follow_the_move() {
    let source = concat!(
        "<a href=\"sibling.md\">S</a>\n",
        "<a href='sub/child.md#part'>C</a>\n",
        "<a href=../index.md?x=1>P</a>\n",
        "<a href=\"a.md\">self</a>\n",
        "<a\n class=\"x\"\n href = './nested.md'>multiline tag</a>\n",
        "<a href=\"https://example.com/x.md\">E</a>\n",
        "<a href=\"#frag\">F</a>\n",
        "`<a href=\"sibling.md\">code</a>`\n",
        "```html\n<a href=\"sibling.md\">fenced</a>\n```\n",
    );
    let rewrite =
        rewrite_moved_document_links(source, Path::new("/docs/notes/a.md"), Path::new("/docs/archive/deep/a.md"));
    assert_eq!(rewrite.replacements, 4, "{}", rewrite.text);
    assert!(rewrite.text.contains("<a href=\"../../notes/sibling.md\">S</a>"));
    assert!(rewrite.text.contains("<a href='../../notes/sub/child.md#part'>C</a>"));
    assert!(rewrite.text.contains("<a href=../../index.md?x=1>P</a>"));
    assert!(rewrite.text.contains("<a href=\"a.md\">self</a>"), "same-name self link stays as written");
    assert!(rewrite.text.contains("href = '../../notes/nested.md'>multiline tag</a>"));
    assert!(rewrite.text.contains("<a href=\"https://example.com/x.md\">E</a>"));
    assert!(rewrite.text.contains("<a href=\"#frag\">F</a>"));
    assert!(rewrite.text.contains("`<a href=\"sibling.md\">code</a>`"));
    assert!(rewrite.text.contains("```html\n<a href=\"sibling.md\">fenced</a>\n```"));

    let renamed_self = rewrite_moved_document_links(
        "<a href=\"a.md\">self</a>\n",
        Path::new("/docs/notes/a.md"),
        Path::new("/docs/archive/b.md"),
    );
    assert_eq!(renamed_self.replacements, 1);
    assert_eq!(renamed_self.text, "<a href=\"b.md\">self</a>\n");
}

#[test]
fn malformed_html_is_ignored_and_later_valid_tags_are_still_found() {
    let malformed = concat!(
        "<a href=\"unterminated",
        "<a href='./target.md",
        "<a href=./target.md",
        "<a href=>",
        "<a href=\"./target.md\"",
    );
    let rewrite = rewrite_links_for_move(
        malformed,
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &[],
    );
    assert_eq!(rewrite.replacements, 0);
    assert_eq!(rewrite.text, malformed);

    // An overlong malformed start tag is abandoned by the safety bound and
    // scanning resumes, so a later valid tag still rewrites.
    let mut long = String::from("<a ");
    long.push_str(&"x".repeat(70_000));
    long.push_str("\n<a href=\"./target.md\">ok</a>\n");
    let recovered = rewrite_links_for_move(
        &long,
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &[],
    );
    assert_eq!(recovered.replacements, 1);
    assert!(recovered.text.ends_with("<a href=\"./renamed.md\">ok</a>\n"));
}

#[test]
fn multiline_markdown_links_labels_destinations_titles_and_references_rewrite() {
    let source = concat!(
        "Inline [multi\nline](./target.md#part) after.\n\n",
        "Nested [a [b] c \\] d](./target.md) and escaped \\[not](./target.md).\n\n",
        "[dest\n wrapped](\n  ./target.md\n  \"multi\nline title\"\n)\n\n",
        "[angle](<./target.md> \"t\") and [angle\nwrap](<./target.md>)\n\n",
        "[ref]: ./target.md \"multi\nline title\"\n\n",
        "[ref2]: <./target.md>\n  'next\n  line'\n\n",
        "[ref3\nlabel]:\n  ./target.md\n\n",
        "`[code\nspan](./target.md)`\n\n",
        "```md\n[multi\nline](./target.md)\n```\n",
        "No blank line [not\n\na link](./target.md).\n",
    );
    let rewrite = rewrite_links_for_move(
        source,
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &[],
    );
    assert_eq!(rewrite.replacements, 8, "{}", rewrite.text);
    assert!(rewrite.text.contains("Inline [multi\nline](./renamed.md#part) after."));
    assert!(rewrite.text.contains("Nested [a [b] c \\] d](./renamed.md)"));
    assert!(rewrite.text.contains("and escaped \\[not](./target.md)."));
    assert!(rewrite.text.contains("[dest\n wrapped](\n  ./renamed.md\n  \"multi\nline title\"\n)"));
    assert!(rewrite.text.contains("[angle](<./renamed.md> \"t\")"));
    assert!(rewrite.text.contains("[angle\nwrap](<./renamed.md>)"));
    assert!(rewrite.text.contains("[ref]: ./renamed.md \"multi\nline title\""));
    assert!(rewrite.text.contains("[ref2]: <./renamed.md>\n  'next\n  line'"));
    assert!(rewrite.text.contains("[ref3\nlabel]:\n  ./renamed.md"));
    assert!(rewrite.text.contains("`[code\nspan](./target.md)`"));
    assert!(rewrite.text.contains("```md\n[multi\nline](./target.md)\n```"));
    assert!(rewrite.text.contains("No blank line [not\n\na link](./target.md)."));
}

#[test]
fn multiline_markdown_and_html_links_in_a_moved_document_are_rebased() {
    let source = concat!(
        "[multi\nline](./sibling.md#p)\n",
        "[wrapped](\n sibling.md\n \"multi\nline\"\n)\n",
        "<a\nhref='./sibling.md'>html</a>\n",
        "[ref]: ./sibling.md \"t\nline\"\n",
        "<a href=\"#top\">top</a>\n",
    );
    let rewrite =
        rewrite_moved_document_links(source, Path::new("/docs/notes/a.md"), Path::new("/docs/archive/deep/a.md"));
    assert_eq!(rewrite.replacements, 4, "{}", rewrite.text);
    assert!(rewrite.text.contains("[multi\nline](../../notes/sibling.md#p)"));
    assert!(rewrite.text.contains("[wrapped](\n ../../notes/sibling.md\n \"multi\nline\"\n)"));
    assert!(rewrite.text.contains("<a\nhref='../../notes/sibling.md'>html</a>"));
    assert!(rewrite.text.contains("[ref]: ../../notes/sibling.md \"t\nline\""));
    assert!(rewrite.text.contains("<a href=\"#top\">top</a>"));
}

#[test]
fn markdown_scanner_does_not_rewrite_inside_html_tag_attributes_or_raw_text() {
    let source = concat!(
        "<a title=\"[fake](./target.md)\" href=\"./target.md\">x</a>\n\n",
        "<div data-link=\"[fake](./target.md)\"></div>\n\n",
        "<script>const s = \"[fake](./target.md)\";</script>\n\n",
        "<!-- [fake](./target.md) -->\n\n",
        "<p>[real](./target.md)</p>\n",
    );
    let rewrite = rewrite_links_for_move(
        source,
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &[],
    );
    assert_eq!(rewrite.replacements, 2, "{}", rewrite.text);
    assert!(rewrite.text.contains("<a title=\"[fake](./target.md)\" href=\"./renamed.md\">x</a>"), "{}", rewrite.text);
    assert!(rewrite.text.contains("<div data-link=\"[fake](./target.md)\"></div>"), "{}", rewrite.text);
    assert!(rewrite.text.contains("<script>const s = \"[fake](./target.md)\";</script>"), "{}", rewrite.text);
    assert!(rewrite.text.contains("<!-- [fake](./target.md) -->"), "{}", rewrite.text);
    assert!(rewrite.text.contains("<p>[real](./renamed.md)</p>"), "{}", rewrite.text);
}

#[test]
fn combined_markdown_html_and_wiki_rewrites_count_once_per_destination() {
    let source = concat!(
        "[md](./target.md) [[target]] <a href=\"./target.md\">html</a>\n",
        "<a href='./target.md?raw=1#part'>quoted</a>\n",
    );
    let rewrite = rewrite_links_for_move(
        source,
        Path::new("/docs/index.md"),
        Path::new("/docs/target.md"),
        Path::new("/docs/renamed.md"),
        &[],
    );
    assert_eq!(rewrite.replacements, 4, "{}", rewrite.text);
    assert_eq!(
        rewrite.text,
        concat!(
            "[md](./renamed.md) [[renamed]] <a href=\"./renamed.md\">html</a>\n",
            "<a href='./renamed.md?raw=1#part'>quoted</a>\n",
        )
    );
}
