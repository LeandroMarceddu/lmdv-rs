//! Unit tests for the pure presentation slide model (OI-214).
//!
//! These parse real Markdown with `lmdv_md` so the top-level-only rule scan is
//! checked against the model the app actually renders. Assertions are about
//! the source slices, titles and first-heading ranges, not parser-internal
//! byte offsets.

use lmdv_md::{Block, MdDoc, parse};

use crate::presentation::{Slide, next, previous, split};

fn text<'a>(doc: &'a MdDoc, range: &std::ops::Range<usize>) -> &'a str {
    &doc.source[range.clone()]
}

#[test]
fn thematic_breaks_split_and_h1s_do_not_take_precedence() {
    let doc = parse("# Intro\n\nFirst.\n\n---\n\n# Next\n\nSecond.\n");
    let slides = split(&doc);

    assert_eq!(slides.len(), 2, "the rule is the only boundary when both kinds exist");
    assert_eq!(slides[0].title, "Intro");
    assert_eq!(slides[1].title, "Next");

    let first = text(&doc, &slides[0].source);
    assert!(first.contains("First."));
    assert!(!first.contains("Next"));
    assert!(!first.contains("---"), "the separator belongs to no slide");

    let second = text(&doc, &slides[1].source);
    assert!(second.contains("Second."));
    assert!(second.starts_with("# Next"));

    assert!(slides[0].source.end <= slides[1].source.start, "slides stay in source order");
    let first_heading = slides[0].heading_source.as_ref().expect("first slide has a heading");
    let second_heading = slides[1].heading_source.as_ref().expect("second slide has a heading");
    assert!(text(&doc, first_heading).starts_with("# Intro"));
    assert!(text(&doc, second_heading).starts_with("# Next"));
}

#[test]
fn asterisk_rules_split_a_document_with_no_headings() {
    let doc = parse("A\n\n***\n\nB\n");
    let slides = split(&doc);

    assert_eq!(slides.len(), 2);
    assert!(text(&doc, &slides[0].source).contains('A'));
    assert!(text(&doc, &slides[1].source).contains('B'));
    assert!(!text(&doc, &slides[0].source).contains("***"));
    assert!(!text(&doc, &slides[1].source).contains("***"));
    assert_eq!(slides[0].title, "");
    assert_eq!(slides[1].title, "");
    assert_eq!(slides[0].heading_source, None);
    assert_eq!(slides[1].heading_source, None);
}

#[test]
fn h1_headings_split_when_there_is_no_thematic_break() {
    let doc = parse("Intro text.\n\n# One\n\nA.\n\n## sub\n\nB.\n\n# Two\n\nC.\n");
    let slides = split(&doc);

    assert_eq!(slides.len(), 3, "a preamble plus one slide per H1");
    assert_eq!(slides.iter().map(|slide| slide.title.as_str()).collect::<Vec<_>>(), vec!["", "One", "Two"]);

    let preamble = text(&doc, &slides[0].source);
    assert!(preamble.contains("Intro text."));
    assert!(!preamble.contains("# One"));
    assert_eq!(slides[0].heading_source, None);

    let one = text(&doc, &slides[1].source);
    assert!(one.starts_with("# One"));
    assert!(one.contains("## sub"), "a level-2 heading is not a boundary");
    assert!(one.contains("B."));
    assert!(!one.contains("# Two"));

    let two = text(&doc, &slides[2].source);
    assert!(two.starts_with("# Two"));
    assert!(two.contains("C."));

    assert_eq!(text(&doc, slides[1].heading_source.as_ref().unwrap()).trim_end(), "# One");
    assert_eq!(text(&doc, slides[2].heading_source.as_ref().unwrap()).trim_end(), "# Two");
}

#[test]
fn a_document_without_a_boundary_is_one_slide() {
    let doc = parse("Just text.\n\n## Sub\n\nMore.\n");
    let slides = split(&doc);

    assert_eq!(slides.len(), 1);
    assert_eq!(slides[0].source, 0..doc.source.len());
    // The first heading of any level still supplies the title and its source.
    assert_eq!(slides[0].title, "Sub");
    assert_eq!(text(&doc, slides[0].heading_source.as_ref().unwrap()).trim_end(), "## Sub");
}

#[test]
fn a_thematic_break_inside_a_quote_is_not_a_split() {
    let doc = parse("Before.\n\n> quoted line\n>\n> ---\n>\n> after rule\n\nAfter.\n");

    // Sanity-check the premise: the rule is nested, not a top-level block.
    assert!(doc.blocks.iter().any(|block| match block {
        Block::Quote { blocks, .. } => blocks.iter().any(|inner| matches!(inner, Block::Rule)),
        _ => false,
    }));

    let slides = split(&doc);
    assert_eq!(slides.len(), 1, "only top-level rules are boundaries");
    assert_eq!(slides[0].source, 0..doc.source.len());
    let whole = text(&doc, &slides[0].source);
    assert!(whole.contains("Before."));
    assert!(whole.contains("After."));
}

#[test]
fn adjacent_rules_do_not_produce_an_empty_slide() {
    let doc = parse("Before.\n\n---\n\n---\n\nAfter.\n");
    let slides = split(&doc);

    assert_eq!(slides.len(), 2);
    assert!(slides.iter().all(|slide| !slide.source.is_empty()));
    assert!(text(&doc, &slides[0].source).contains("Before."));
    assert!(!text(&doc, &slides[0].source).contains("After."));
    assert!(text(&doc, &slides[1].source).contains("After."));
    assert!(!text(&doc, &slides[1].source).contains("Before."));
    assert!(slides.iter().all(|slide| !text(&doc, &slide.source).contains("---")));
}

#[test]
fn navigation_clamps_without_wrapping() {
    assert_eq!(next(0, 3), 1);
    assert_eq!(next(1, 3), 2);
    assert_eq!(next(2, 3), 2, "the last slide stays put");
    assert_eq!(next(9, 3), 2);
    assert_eq!(next(0, 1), 0);
    assert_eq!(next(0, 0), 0, "no slides is safe");
    assert_eq!(next(usize::MAX, 3), 2);

    assert_eq!(previous(2, 3), 1);
    assert_eq!(previous(1, 3), 0);
    assert_eq!(previous(0, 3), 0, "the first slide stays put");
    assert_eq!(previous(0, 1), 0);
    assert_eq!(previous(0, 0), 0);
    assert_eq!(previous(usize::MAX, 3), 2, "an invalid index clamps into range");
}

#[test]
fn an_empty_document_is_one_empty_slide() {
    let doc = parse("");
    let slides = split(&doc);

    assert_eq!(slides, vec![Slide { title: String::new(), source: 0..0, heading_source: None, blocks: 0..0 }]);
}

/// The slide model keeps the full document's block indices: a reference on one
/// slide can point at a definition whose block belongs to a different slide.
#[test]
fn footnote_reference_and_definition_split_across_slides() {
    let doc = parse(
        "# Slide one\n\nA claim with a note.[^shared]\n\n---\n\n# Slide two\n\n[^shared]: The resolved note text.\n",
    );
    let slides = split(&doc);

    assert_eq!(slides.len(), 2);
    // Slide one holds the reference; the definition's generated footnote
    // section belongs to slide two, yet the model knows the label globally.
    assert!(text(&doc, &slides[0].source).contains("[^shared]"));
    assert!(!slides[0].blocks.contains(&(doc.blocks.len() - 1)), "the footnote section is not on slide one");
    assert!(slides[1].blocks.contains(&(doc.blocks.len() - 1)), "the footnote section is on slide two");
    assert_eq!(doc.footnotes.len(), 1, "the full model resolves the label");
    assert_eq!(doc.footnotes[0].label, "shared");
}

/// The other direction: the definition precedes the reference.
#[test]
fn footnote_definition_before_its_reference_still_resolves_in_the_model() {
    let doc = parse("# Definitions\n\n[^shared]: The resolved note text.\n\n---\n\n# Later\n\nA claim.[^shared]\n");
    let slides = split(&doc);

    assert_eq!(slides.len(), 2);
    assert!(text(&doc, &slides[0].source).contains("[^shared]: The resolved note text."));
    assert!(text(&doc, &slides[1].source).contains("A claim.[^shared]"));
    assert!(!text(&doc, &slides[1].source).contains("[^shared]:"), "the definition stays on the earlier slide");
    assert_eq!(doc.footnotes.len(), 1);
    assert!(
        slides[1].blocks.contains(&(doc.blocks.len() - 1)),
        "the generated footnote section is drawn on the reference slide"
    );
}

/// A reference with no definition anywhere still yields slides; the model
/// records no footnote so the reference is drawn literally.
#[test]
fn a_missing_footnote_definition_keeps_the_slides_and_has_no_entry() {
    let doc = parse("# One\n\nA claim.[^gone]\n\n---\n\n# Two\n\nNothing here.\n");
    let slides = split(&doc);

    assert_eq!(slides.len(), 2);
    assert!(text(&doc, &slides[0].source).contains("[^gone]"));
    assert!(doc.footnotes.is_empty());
    assert!(!doc.blocks.iter().any(|block| matches!(block, Block::FootnoteDefs)));
}
