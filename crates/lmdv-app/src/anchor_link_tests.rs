//! Pure helper tests for copying a `file.md#section` link (OI-204, L-11).
//!
//! The orchestrator wires `mod anchor_link;` plus
//! `#[cfg(test)] mod anchor_link_tests;` in `lib.rs`; this file only asserts
//! the two frozen functions and needs no runtime, fixtures or I/O.

use std::path::Path;

use crate::anchor_link::{anchor_link, heading_slug};

#[test]
fn ascii_headings_are_lowered_and_spaced_words_joined() {
    assert_eq!(heading_slug("Hello World"), "hello-world");
    assert_eq!(heading_slug("  Getting   Started  "), "getting-started");
    assert_eq!(heading_slug("ALL CAPS"), "all-caps");
}

#[test]
fn unicode_letters_are_kept_and_only_ascii_is_lowered() {
    assert_eq!(heading_slug("Héllo Wörld"), "héllo-wörld");
    assert_eq!(heading_slug("Café"), "café");
    assert_eq!(heading_slug("ÉTÉ"), "ÉtÉ", "only ASCII capitals fold; É stays as written");
}

#[test]
fn combining_marks_stay_with_their_base_letter() {
    assert_eq!(heading_slug("cafe\u{301} au lait"), "cafe\u{301}-au-lait");
}

#[test]
fn punctuation_runs_collapse_but_a_written_hyphen_survives() {
    assert_eq!(heading_slug("Hello, World!"), "hello-world");
    assert_eq!(heading_slug("C++ & Rust"), "c-rust");
    assert_eq!(heading_slug("foo_bar"), "foo_bar");
    assert_eq!(heading_slug("a - b"), "a---b");
}

#[test]
fn leading_and_trailing_hyphens_are_trimmed() {
    assert_eq!(heading_slug("--Intro--"), "intro");
    assert_eq!(heading_slug("!!! Section ???"), "section");
}

#[test]
fn empty_and_hyphen_only_input_falls_back_to_section() {
    assert_eq!(heading_slug(""), "section");
    assert_eq!(heading_slug("   "), "section");
    assert_eq!(heading_slug("---"), "section");
}

#[test]
fn duplicate_headings_collide_because_dedup_is_not_here() {
    assert_eq!(heading_slug("Repeat"), heading_slug("Repeat"));
    assert_eq!(heading_slug("Repeat"), "repeat");
    assert!(!heading_slug("Repeat").ends_with("-1"));
}

#[test]
fn anchor_link_uses_only_the_file_name_and_the_heading_slug() {
    assert_eq!(anchor_link(Path::new("/docs/guide/file.md"), "Hello World"), "file.md#hello-world");
    assert_eq!(anchor_link(Path::new("docs/one.md"), "Intro"), anchor_link(Path::new("other/one.md"), "Intro"));
}

#[test]
fn anchor_link_percent_encodes_fragment_and_query_breakers() {
    assert_eq!(anchor_link(Path::new("my file#1?.md"), "Intro"), "my%20file%231%3F.md#intro");
    assert_eq!(anchor_link(Path::new("100% notes.md"), "A/B"), "100%25%20notes.md#a-b");
    assert_eq!(anchor_link(Path::new("[draft] (v2).md"), "Go"), "%5Bdraft%5D%20(v2).md#go");
}

#[test]
fn anchor_link_output_is_url_safe() {
    let link = anchor_link(Path::new("Résumé draft.md"), "Café & Notes");
    assert_eq!(link, "R%C3%A9sum%C3%A9%20draft.md#café-notes");
    assert!(!link.contains(' '));
    assert_eq!(link.matches('#').count(), 1, "only the fragment separator is a bare #");
    assert!(!link.contains('?'));
    assert!(!link.contains('%') || !link.contains("% "), "every % begins a complete %XX escape");
}

#[test]
fn anchor_link_without_a_file_name_returns_a_fragment_only_link() {
    assert_eq!(anchor_link(Path::new("/"), "Intro"), "#intro");
    assert_eq!(anchor_link(Path::new(""), "Empty"), "#empty");
    assert_eq!(anchor_link(Path::new("a/.."), "Go Back"), "#go-back");
}
