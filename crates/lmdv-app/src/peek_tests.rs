//! Unit tests for the link-hover preview (OI-209).
//!
//! Every document comes from `lmdv_md::parse`; no window, view, filesystem or
//! locale is involved. These exercise the public `from_doc` function only.

use crate::peek::{Peek, from_doc};

#[test]
fn heading_and_first_paragraph_after_it() {
    let doc = lmdv_md::parse("Before the heading.\n\n# Title\n\nFirst *emphasized* paragraph.\n\nSecond paragraph.\n");

    assert_eq!(
        from_doc(&doc),
        Peek { title: "Title".to_owned(), summary: "First emphasized paragraph.".to_owned(), line: 3 },
        "the paragraph before the heading is not the preview, and Markdown markers are not drawn"
    );
}

#[test]
fn no_heading_uses_the_first_paragraph_and_line_one() {
    let doc = lmdv_md::parse("Just a paragraph.\n\nAnother paragraph.\n");

    assert_eq!(from_doc(&doc), Peek { title: String::new(), summary: "Just a paragraph.".to_owned(), line: 1 });
}

#[test]
fn no_paragraph_leaves_an_empty_summary() {
    let heading_only = lmdv_md::parse("# Title\n");
    assert_eq!(from_doc(&heading_only), Peek { title: "Title".to_owned(), summary: String::new(), line: 1 });

    let code_only = lmdv_md::parse("# Title\n\n```rust\nlet x = 1;\n```\n");
    assert_eq!(
        from_doc(&code_only),
        Peek { title: "Title".to_owned(), summary: String::new(), line: 1 },
        "a fenced block is not a paragraph and its source is not copied"
    );
}

#[test]
fn a_long_paragraph_stops_at_160_characters_on_a_char_boundary() {
    // 159 ASCII characters, then a two-byte one: the cap falls inside a
    // multibyte character if it counts bytes or cuts at a raw offset.
    let body = format!("{}é{}", "a".repeat(159), "z".repeat(32));
    let doc = lmdv_md::parse(&format!("# Title\n\n{body}\n"));

    let peek = from_doc(&doc);
    assert_eq!(peek.title, "Title");
    assert_eq!(peek.line, 1);
    assert_eq!(peek.summary.chars().count(), 160, "the cap counts characters, not bytes");
    assert_eq!(peek.summary.chars().last(), Some('é'), "the multibyte character stays whole");
    assert!(!peek.summary.contains('z'), "nothing past the cap is kept");
    assert!(!peek.summary.contains('…'), "no ellipsis is appended");
}

#[test]
fn a_link_heavy_paragraph_keeps_only_the_drawn_text() {
    let doc = lmdv_md::parse(
        "# Ref\n\n![logo](./logo.png)\n\nRead [alpha](https://example.com/secret) and [beta](./beta.md).\n",
    );
    assert_eq!(
        from_doc(&doc),
        Peek { title: "Ref".to_owned(), summary: "Read alpha and beta.".to_owned(), line: 1 },
        "an image-only paragraph has no plain text, so the next one is used"
    );

    let mixed = lmdv_md::parse("# Ref\n\nSee [alpha](https://example.com/secret) with $x^2$ and ![pic](./p.png).\n");
    let peek = from_doc(&mixed);
    assert!(peek.summary.contains("See alpha with"), "link labels are drawn: {:?}", peek.summary);
    assert!(!peek.summary.contains("secret"), "no link destination");
    assert!(!peek.summary.contains("x^2"), "no formula source");
    assert!(!peek.summary.contains("./p.png"), "no image destination");
    assert!(!peek.summary.contains(lmdv_md::OBJECT_CHAR), "no object placeholders");
}

#[test]
fn an_empty_document_has_no_title_or_summary() {
    let doc = lmdv_md::parse("");
    assert_eq!(from_doc(&doc), Peek { title: String::new(), summary: String::new(), line: 1 });

    let blank = lmdv_md::parse("   \n\n\t\n");
    assert_eq!(from_doc(&blank), Peek { title: String::new(), summary: String::new(), line: 1 });
}

#[test]
fn the_anchor_key_is_stable_per_link_and_differs_between_link_positions() {
    use crate::peek::anchor_key;

    let first = anchor_key(Some([40.0, 100.0, 90.0, 18.0]));
    assert_eq!(first, anchor_key(Some([40.0, 100.0, 90.0, 18.0])), "one link box keeps one key");
    assert_ne!(first, anchor_key(Some([40.0, 140.0, 90.0, 18.0])), "another line is another anchor");
    assert_ne!(first, anchor_key(Some([180.0, 100.0, 60.0, 18.0])), "another link on the same line is another anchor");
    assert_eq!(anchor_key(None), "link-peek-anchor", "the first frame has a stable fallback");
}
