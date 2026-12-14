//! OI-237 regressions for the pure diagnostics engine.
//!
//! Wired from `diagnostics.rs` with `#[path]` so no shared crate-root module
//! declaration is needed. Every test here is pure: an in-memory inventory, a
//! parsed `MdDoc` and no filesystem, Rune or window state.

use super::*;

fn inv(entries: &[(&str, u64)]) -> Inventory {
    Inventory::new(entries.iter().map(|(path, metric)| ((*path).to_owned(), *metric)))
}

fn broken(markdown: &str, files: &Inventory) -> Vec<String> {
    let doc = lmdv_md::parse(markdown);
    collect(&doc, Some(files), MAX_IMAGE_BYTES)
        .into_iter()
        .filter(|finding| finding.kind == FindingKind::BrokenLink)
        .map(|finding| finding.detail)
        .collect()
}

#[test]
fn wiki_aliases_resolve_through_every_markdown_extension() {
    let files = inv(&[
        ("note.md", 10),
        ("other.markdown", 10),
        ("third.mdown", 10),
        ("deep/mkd", 10),
        ("fifth.mkdn", 10),
        ("sixth.mdwn", 10),
        ("seventh.markdn", 10),
        ("eighth.mdtxt", 10),
    ]);
    for name in ["note", "other", "third", "deep/mkd", "fifth", "sixth", "seventh", "eighth"] {
        assert!(broken(&format!("[a]({name})"), &files).is_empty(), "{name} is a real wiki alias");
    }
    assert_eq!(broken("[a](missing)", &files), ["missing"]);
}

#[test]
fn index_and_readme_folder_shortcuts_resolve() {
    let files = inv(&[("guide/index.md", 10), ("upper/README.md", 10), ("lower/readme.markdown", 10)]);
    assert!(broken("[a](guide)", &files).is_empty());
    assert!(broken("[a](guide/)", &files).is_empty());
    assert!(broken("[a](upper)", &files).is_empty());
    assert!(broken("[a](lower)", &files).is_empty());
    assert_eq!(broken("[a](absent)", &files), ["absent"]);
}

#[test]
fn percent_encoded_paths_and_query_fragment_suffixes_resolve() {
    let files = inv(&[("my notes.md", 10), ("next.md", 10)]);
    assert!(broken("[a](my%20notes.md)", &files).is_empty());
    assert!(broken("[a](./my%20notes.md#top)", &files).is_empty());
    assert!(broken("[a](next.md?plain=1#part)", &files).is_empty());
    assert!(broken("[a](next#part)", &files).is_empty());
    assert_eq!(broken("[a](my%20note.md)", &files), ["my note.md"]);
}

#[test]
fn external_refused_and_network_spellings_are_not_local_lookups() {
    let files = inv(&[("https:example.com", 10)]);
    let doc = lmdv_md::parse(
        "[web](https://example.com/x.md) [mail](mailto:a@example.com) [script](javascript:alert%281%29)\n\n\
         [file](file:///etc/passwd) [share](//host/share/x.md)\n",
    );
    let findings = collect(&doc, Some(&files), MAX_IMAGE_BYTES);
    assert!(findings.iter().all(|finding| finding.kind != FindingKind::BrokenLink));

    for refused in [
        "#top",
        "fn:1",
        "fnref:1",
        "copy-code:0",
        "details:x",
        "media:x",
        "image:b:1",
        "data:text/plain,x",
        "vbscript:msgbox",
        "C:x.md",
        r"\\host\share\x.md",
        "/abs/x.md",
        "../escape.md",
    ] {
        assert_eq!(normalize(refused), None, "{refused} must not be a local lookup");
    }
}

#[test]
fn a_tiny_file_with_huge_dimensions_is_oversized_by_pixels() {
    let doc = lmdv_md::parse("![big](assets/tiny.png)\n");
    let pixels = MAX_IMAGE_PIXELS + 1;
    let files = inv(&[("assets/tiny.png", pixels | lmdv_io::diagnostics::IMAGE_PIXELS_FLAG), ("assets/unused.png", 3)]);
    let findings = collect(&doc, Some(&files), MAX_IMAGE_BYTES);
    let over = findings
        .iter()
        .find(|finding| finding.kind == FindingKind::OversizedImage)
        .expect("a verified pixel count over the budget");
    assert!(over.detail.starts_with("assets/tiny.png"));
    assert!(over.detail.contains(&format!("{pixels} pixels")));
    assert!(!over.detail.contains("unverified"), "a decoded header is verified");

    // Exactly at the budget is fine, and an explicit smaller budget is honored.
    let at_budget = inv(&[("assets/tiny.png", MAX_IMAGE_PIXELS | lmdv_io::diagnostics::IMAGE_PIXELS_FLAG)]);
    assert!(
        collect(&doc, Some(&at_budget), MAX_IMAGE_BYTES)
            .iter()
            .all(|finding| finding.kind != FindingKind::OversizedImage)
    );
    let small_budget = inv(&[("assets/tiny.png", 101 | lmdv_io::diagnostics::IMAGE_PIXELS_FLAG)]);
    assert!(
        collect_with_limits(&doc, Some(&small_budget), MAX_IMAGE_BYTES, 100)
            .iter()
            .any(|finding| finding.kind == FindingKind::OversizedImage)
    );
}

#[test]
fn undecodable_images_fall_back_to_file_size_and_say_unverified() {
    let doc = lmdv_md::parse("![x](assets/huge.png)\n");
    let files = inv(&[("assets/huge.png", MAX_IMAGE_BYTES + 1)]);
    let findings = collect(&doc, Some(&files), MAX_IMAGE_BYTES);
    let over = findings
        .iter()
        .find(|finding| finding.kind == FindingKind::OversizedImage)
        .expect("the untagged size still trips the byte cap");
    assert!(over.detail.starts_with("assets/huge.png"));
    assert!(over.detail.contains("unverified"));
    assert!(over.detail.contains(&format!("{} bytes", MAX_IMAGE_BYTES + 1)));

    let within = inv(&[("assets/huge.png", MAX_IMAGE_BYTES)]);
    assert!(
        collect(&doc, Some(&within), MAX_IMAGE_BYTES).iter().all(|finding| finding.kind != FindingKind::OversizedImage)
    );
}

#[test]
fn findings_stay_sorted_and_deduplicated_with_the_new_details() {
    let doc = lmdv_md::parse("# A\n\n# A\n\n[x](gone.md)\n");
    let first = collect(&doc, Some(&inv(&[])), MAX_IMAGE_BYTES);
    let second = collect(&doc, Some(&inv(&[])), MAX_IMAGE_BYTES);
    assert_eq!(first, second);
    assert!(
        first
            .windows(2)
            .all(|pair| (pair[0].line, pair[0].kind, &pair[0].detail) <= (pair[1].line, pair[1].kind, &pair[1].detail))
    );
}
