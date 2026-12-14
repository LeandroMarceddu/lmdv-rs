//! OI-237/OI-240/OI-241 regressions for the pure diagnostics engine.
//!
//! Wired from `diagnostics.rs` with `#[path]` so no shared crate-root module
//! declaration is needed. The spelling and metric tests are pure (an in-memory
//! inventory and a parsed `MdDoc`); the OI-240/OI-241 end-to-end cases use a
//! temp folder through the real worker inventory so the formats and symlinks
//! are exercised without Rune or window state.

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
fn malformed_images_are_a_real_finding_not_an_unverified_size_guess() {
    let doc = lmdv_md::parse("![x](assets/broken.png)\n");
    let size = 7u64;
    let files = inv(&[(
        "assets/broken.png",
        size | lmdv_io::diagnostics::IMAGE_MALFORMED_FLAG | lmdv_io::diagnostics::IMAGE_PIXELS_FLAG,
    )]);
    let findings = collect(&doc, Some(&files), MAX_IMAGE_BYTES);
    let malformed = findings
        .iter()
        .find(|finding| finding.kind == FindingKind::MalformedImage)
        .expect("a truncated/malformed image is a real finding");
    assert!(malformed.detail.starts_with("assets/broken.png"));
    assert!(malformed.detail.contains("malformed"));
    assert!(!malformed.detail.contains("unverified"));
    assert_eq!(malformed.detail, format!("assets/broken.png ({size} bytes, malformed image)"));

    let huge_plain = inv(&[("assets/broken.png", MAX_IMAGE_BYTES + 1)]);
    assert!(
        collect(&doc, Some(&huge_plain), MAX_IMAGE_BYTES)
            .iter()
            .all(|finding| finding.kind != FindingKind::OversizedImage && finding.kind != FindingKind::MalformedImage),
        "an unverified byte size is never reported as an image diagnostic"
    );
}

fn png_header(width: u32, height: u32) -> Vec<u8> {
    let mut header = vec![0u8; 24];
    header[..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    header[12..16].copy_from_slice(b"IHDR");
    header[16..20].copy_from_slice(&width.to_be_bytes());
    header[20..24].copy_from_slice(&height.to_be_bytes());
    header
}

fn ico_header(width: u8, height: u8) -> Vec<u8> {
    let mut header = vec![0u8; 22];
    header[2..4].copy_from_slice(&1u16.to_le_bytes());
    header[4..6].copy_from_slice(&1u16.to_le_bytes());
    header[6] = width;
    header[7] = height;
    header
}

#[test]
fn truncated_png_malformed_svg_ico_and_tiny_large_png_are_verified_end_to_end() {
    let temp = tempfile::TempDir::new().unwrap();
    let mut truncated_png = png_header(100, 100);
    truncated_png.truncate(12);
    std::fs::write(temp.path().join("truncated.png"), &truncated_png).unwrap();
    std::fs::write(temp.path().join("bad.svg"), b"<svg width=\"100\"").unwrap();
    std::fs::write(temp.path().join("app.ico"), ico_header(32, 16)).unwrap();
    std::fs::write(temp.path().join("huge.png"), png_header(10_000, 10_000)).unwrap();

    let files = Inventory::new(lmdv_io::diagnostics::inventory(temp.path()).unwrap());
    assert_eq!(files.size("app.ico"), Some((32u64 * 16) | lmdv_io::diagnostics::IMAGE_PIXELS_FLAG));
    assert_eq!(files.size("huge.png"), Some(100_000_000 | lmdv_io::diagnostics::IMAGE_PIXELS_FLAG));
    assert_eq!(
        files.size("truncated.png"),
        Some((truncated_png.len() as u64) | lmdv_io::diagnostics::IMAGE_MALFORMED_FLAG)
    );

    let doc = lmdv_md::parse("![a](truncated.png)\n\n![b](bad.svg)\n\n![c](app.ico)\n\n![d](huge.png)\n");
    let findings = collect_with_limits(&doc, Some(&files), MAX_IMAGE_BYTES, 500);
    let malformed: Vec<_> = findings
        .iter()
        .filter(|finding| finding.kind == FindingKind::MalformedImage)
        .map(|finding| finding.detail.as_str())
        .collect();
    assert_eq!(malformed.len(), 2, "truncated PNG and malformed SVG are malformed findings: {malformed:?}");
    assert!(malformed.iter().any(|detail| detail.starts_with("truncated.png")));
    assert!(malformed.iter().any(|detail| detail.starts_with("bad.svg")));
    let oversized: Vec<_> = findings
        .iter()
        .filter(|finding| finding.kind == FindingKind::OversizedImage)
        .map(|finding| finding.detail.as_str())
        .collect();
    assert!(oversized.contains(&"app.ico (512 pixels)"), "{oversized:?}");
    assert!(oversized.contains(&"huge.png (100000000 pixels)"), "{oversized:?}");
    assert!(findings.iter().all(|finding| !finding.detail.contains("unverified")));
}

#[cfg(unix)]
#[test]
fn links_through_symlinked_files_and_directories_are_not_broken() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path();
    let outside = tempfile::TempDir::new().unwrap();
    std::fs::write(outside.path().join("note.md"), b"# Note\n").unwrap();
    std::fs::create_dir_all(outside.path().join("pics")).unwrap();
    std::fs::write(outside.path().join("pics/pic.png"), png_header(10, 10)).unwrap();
    symlink(outside.path().join("note.md"), root.join("linked.md")).unwrap();
    symlink(outside.path().join("pics"), root.join("linked-dir")).unwrap();
    symlink(root.join("missing.md"), root.join("broken.md")).unwrap();

    let doc = lmdv_md::parse("[ok](linked.md) [missing](broken.md)\n\n![pic](linked-dir/pic.png)\n");
    let files = Inventory::new(lmdv_io::diagnostics::inventory(root).unwrap());
    let findings = collect(&doc, Some(&files), MAX_IMAGE_BYTES);
    let broken: Vec<_> = findings
        .iter()
        .filter(|finding| finding.kind == FindingKind::BrokenLink)
        .map(|finding| finding.detail.as_str())
        .collect();
    assert_eq!(broken, ["broken.md"], "only the genuinely missing symlink target is broken");
    assert!(
        findings.iter().all(|finding| finding.kind != FindingKind::OversizedImage),
        "the linked 10x10 image verifies as small"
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
