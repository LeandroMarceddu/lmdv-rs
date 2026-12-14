//! Pure Markdown diagnostics (OI-223).
//!
//! This module knows nothing about Rune, paths on disk, jobs or the filesystem:
//! the caller supplies a parsed [`MdDoc`] and, optionally, a bounded inventory
//! of the document folder gathered by `lmdv_io::diagnostics::inventory` on a
//! worker. Every check is deterministic and the findings are sorted by source
//! line then kind then message, so a panel, a test and a golden all see the
//! same order. With no inventory, only the checks that need no files run.
//!
//! Six families are reported:
//!
//! * a relative link/image destination that is not in the folder inventory;
//! * a heading id used more than once;
//! * a footnote reference with no definition (already recorded by the parser);
//! * a file under `assets/` that no link or image references;
//! * a referenced image whose verified dimensions exceed the pixel budget;
//! * a referenced image whose bounded header is genuinely truncated or
//!   malformed (OI-241), reported as a real finding rather than a byte-size
//!   guess.
//!
//! OI-237: link spelling is shared with the real resolver in [`crate::links`],
//! and oversized images use a bounded header probe from the worker inventory
//! rather than file size alone. OI-240 follows symlinks in that inventory the
//! way the real resolver does; OI-241 verifies every renderable image format.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use lmdv_md::{Block, DiagnosticCode, Inline, MdDoc};

/// The reader's asset byte cap (32 MiB), kept as a public limit for callers.
/// Image diagnostics no longer guess from bytes: they use verified dimensions
/// or a malformed-header verdict (OI-241).
pub const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Decoded images with more pixels than this are reported (64 megapixels,
/// `lmdv_io::path_policy::MAX_IMAGE_PIXELS`).
pub const MAX_IMAGE_PIXELS: u64 = 64_000_000;

/// The family a finding belongs to; the panel localizes its label via `key`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FindingKind {
    BrokenLink,
    DuplicateSlug,
    UndefinedFootnote,
    OrphanAsset,
    OversizedImage,
    MalformedImage,
}

impl FindingKind {
    /// The catalog key used as the row's label.
    pub const fn key(self) -> &'static str {
        match self {
            Self::BrokenLink => "diag.brokenLink",
            Self::DuplicateSlug => "diag.duplicateSlug",
            Self::UndefinedFootnote => "diag.undefinedFootnote",
            Self::OrphanAsset => "diag.orphanAsset",
            Self::OversizedImage => "diag.oversizedImage",
            Self::MalformedImage => "diag.malformedImage",
        }
    }
}

/// One diagnostic row. `line` is 0-based; `source` is the byte range to reveal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub kind: FindingKind,
    /// A short, human-readable detail (destination, slug, label or file name).
    pub detail: String,
    pub line: usize,
    pub source: Option<Range<usize>>,
}

/// A folder listing folded into a lookup table.
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    /// Slash-separated relative path to byte size.
    files: BTreeMap<String, u64>,
}

impl Inventory {
    /// Builds an inventory from `(relative path, size)` pairs.
    pub fn new(entries: impl IntoIterator<Item = (String, u64)>) -> Self {
        let files = entries.into_iter().collect();
        Self { files }
    }

    /// Whether a path is present, trying exactly the spellings the real link
    /// resolver probes (OI-237): the name itself, each Markdown extension and
    /// `index`/`README`/`readme` inside the folder spelling.
    pub fn has(&self, relative: &str) -> bool {
        if relative.is_empty() {
            return false;
        }
        let path = relative.trim_start_matches("./");
        crate::links::local_spelling_candidates(path)
            .iter()
            .any(|candidate| self.files.contains_key(candidate.as_str()))
    }

    /// The raw metric of one file: a byte size, or a tagged pixel count from
    /// the worker's bounded image-header probe.
    pub fn size(&self, relative: &str) -> Option<u64> {
        self.files.get(relative.trim_start_matches("./")).copied()
    }

    /// The inventoried files under `assets/`, in order.
    pub fn assets(&self) -> impl Iterator<Item = (&str, u64)> {
        self.files.iter().filter(|(path, _)| path.starts_with("assets/")).map(|(path, size)| (path.as_str(), *size))
    }
}

/// Computes every finding for `doc`, using the default pixel budget
/// ([`MAX_IMAGE_PIXELS`]).
///
/// `inventory` gates the three file-backed checks. `max_image_bytes` is kept
/// in the signature for compatibility; image findings now come only from
/// verified dimensions or an explicit malformed-header verdict (OI-241), never
/// from an unverified byte-size guess.
pub fn collect(doc: &MdDoc, inventory: Option<&Inventory>, max_image_bytes: u64) -> Vec<Finding> {
    collect_with_limits(doc, inventory, max_image_bytes, MAX_IMAGE_PIXELS)
}

/// [`collect`] with an explicit pixel budget, so a tiny fixture can prove the
/// dimension check without a real large image (OI-237).
pub fn collect_with_limits(
    doc: &MdDoc,
    inventory: Option<&Inventory>,
    _max_image_bytes: u64,
    max_pixels: u64,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    // Duplicate slugs: the parser deduplicates the *ids*, so the collision is
    // visible only by grouping the raw slugs. One row per repeated heading.
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for heading in &doc.headings {
        let slug = lmdv_md::heading_slug(&heading.text);
        if slug.is_empty() {
            continue;
        }
        if !seen.insert(slug.clone()) {
            findings.push(Finding {
                kind: FindingKind::DuplicateSlug,
                detail: format!("{slug} → {}", heading.id),
                line: heading.line,
                source: doc.source_at_line(heading.line),
            });
        }
    }

    // Undefined footnotes are recorded by the parser with a source range.
    for diagnostic in &doc.diagnostics {
        if diagnostic.code == DiagnosticCode::UndefinedFootnote {
            findings.push(Finding {
                kind: FindingKind::UndefinedFootnote,
                detail: diagnostic.message.clone(),
                line: diagnostic.line.unwrap_or(0),
                source: diagnostic.source.clone(),
            });
        }
    }

    let mut inlines: Vec<&Inline> = Vec::new();
    for block in &doc.blocks {
        collect_block_inlines(block, &mut inlines);
    }
    for footnote in &doc.footnotes {
        for block in &footnote.blocks {
            collect_block_inlines(block, &mut inlines);
        }
    }

    // Link destinations, collected once for both broken-link and orphan checks.
    let mut referenced: BTreeSet<String> = BTreeSet::new();
    for inline in &inlines {
        for link in &inline.links {
            let Some(destination) = normalize(&link.dest) else { continue };
            referenced.insert(destination.clone());
            if inventory.is_some_and(|files| !files.has(&destination)) {
                let source = inline.source_map.source_of(link.range.start);
                findings.push(Finding {
                    kind: FindingKind::BrokenLink,
                    detail: destination,
                    line: doc.line_of(source.unwrap_or(0)),
                    source: source.map(|byte| byte..byte),
                });
            }
        }
    }

    // Images: block images carry their own source and srcset; inline ones are
    // recovered from the source scan below so both forms share one path.
    let mut images: Vec<(String, usize, Option<Range<usize>>)> = Vec::new();
    for block in &doc.blocks {
        if let Block::Image(image) = block {
            if let Some(destination) = normalize(&image.src) {
                images.push((destination, image.line, Some(image.source.clone())));
            }
            let candidates = image
                .srcset
                .iter()
                .chain(image.picture.iter().flat_map(|source| source.srcset.iter()))
                .map(|entry| &entry.url);
            for candidate in candidates {
                if let Some(destination) = normalize(candidate) {
                    referenced.insert(destination);
                }
            }
        }
    }
    for (destination, line, source) in scan_inline_images(&doc.source) {
        referenced.insert(destination.clone());
        images.push((destination, line, source));
    }

    if let Some(files) = inventory {
        for (destination, line, source) in images {
            if let Some(metric) = files.size(&destination)
                && let Some((kind, detail)) = image_finding(&destination, metric, max_pixels)
            {
                findings.push(Finding { kind, detail, line, source });
            }
        }
        for (path, _) in files.assets() {
            if !referenced.contains(path) {
                findings.push(Finding {
                    kind: FindingKind::OrphanAsset,
                    detail: path.to_owned(),
                    line: 0,
                    source: None,
                });
            }
        }
    }

    findings.sort_by(|left, right| (left.line, left.kind, &left.detail).cmp(&(right.line, right.kind, &right.detail)));
    // Block images and the inline-image source scan can name the same picture
    // with slightly different source ranges; one finding per line/kind/detail
    // is what the panel and goldens expect.
    findings.dedup_by(|later, earlier| {
        later.line == earlier.line && later.kind == earlier.kind && later.detail == earlier.detail
    });
    findings
}

trait SourceAtLine {
    /// The byte range of a 0-based line's text, when the line exists.
    fn source_at_line(&self, line: usize) -> Option<Range<usize>>;
}

impl SourceAtLine for MdDoc {
    fn source_at_line(&self, line: usize) -> Option<Range<usize>> {
        let start = *self.line_starts.get(line)? as usize;
        let end = self.line_starts.get(line + 1).map_or(self.source.len(), |next| *next as usize);
        Some(start..end)
    }
}

fn collect_block_inlines<'a>(block: &'a Block, out: &mut Vec<&'a Inline>) {
    match block {
        Block::Para(inline) | Block::Heading { inline, .. } => out.push(inline),
        Block::Table(table) => {
            for cell in table.head.iter().chain(table.rows.iter().flatten()) {
                out.push(cell);
            }
        }
        Block::Quote { blocks, .. } => {
            for inner in blocks {
                collect_block_inlines(inner, out);
            }
        }
        Block::List { items, .. } => {
            for item in items {
                for inner in item {
                    collect_block_inlines(inner, out);
                }
            }
        }
        _ => {}
    }
}

/// Normalizes a Markdown destination to the relative path the real resolver
/// probes (OI-237). The rules live in [`crate::links::local_destination_spelling`]
/// so a diagnostic and a click cannot drift apart.
fn normalize(destination: &str) -> Option<String> {
    crate::links::local_destination_spelling(destination).map(|(relative, _)| relative)
}

/// The finding for one inventoried image metric, or `None` when it is healthy.
///
/// A malformed flag is a real diagnostic regardless of size (OI-241). A
/// tagged pixel count is checked against the pixel budget. A plain byte metric
/// belongs to a format or probe the worker could not verify and is never
/// turned into a byte-size guess.
fn image_finding(destination: &str, metric: u64, max_pixels: u64) -> Option<(FindingKind, String)> {
    if metric & lmdv_io::diagnostics::IMAGE_MALFORMED_FLAG != 0 {
        let bytes = metric & !(lmdv_io::diagnostics::IMAGE_MALFORMED_FLAG | lmdv_io::diagnostics::IMAGE_PIXELS_FLAG);
        return Some((FindingKind::MalformedImage, format!("{destination} ({bytes} bytes, malformed image)")));
    }
    if metric & lmdv_io::diagnostics::IMAGE_PIXELS_FLAG != 0 {
        let pixels = metric & !lmdv_io::diagnostics::IMAGE_PIXELS_FLAG;
        return (pixels > max_pixels)
            .then(|| (FindingKind::OversizedImage, format!("{destination} ({pixels} pixels)")));
    }
    None
}

/// Finds inline image destinations from the raw source.
///
/// The model's inline objects carry a range but no URL, so scanning the source
/// is the smallest way to name them. Destinations are deduplicated by the
/// caller through `referenced`/`images`; only well-formed `](...)` pairs are
/// taken, which is enough for a diagnostic and never affects rendering.
fn scan_inline_images(source: &str) -> Vec<(String, usize, Option<Range<usize>>)> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] == b'!'
            && bytes[index + 1] == b'['
            && let Some(open) = source[index + 2..].find("](")
        {
            let dest_start = index + 2 + open + 2;
            if let Some(close) = source[dest_start..].find(')') {
                let raw = &source[dest_start..dest_start + close];
                let destination = raw.split_whitespace().next().unwrap_or(raw).trim_matches('<').trim_matches('>');
                if let Some(destination) = normalize(destination) {
                    let line = source[..index].bytes().filter(|byte| *byte == b'\n').count();
                    out.push((destination, line, Some(index..dest_start + close + 1)));
                }
                index = dest_start + close + 1;
                continue;
            }
        }
        index += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inventory(entries: &[(&str, u64)]) -> Inventory {
        Inventory::new(entries.iter().map(|(path, size)| ((*path).to_owned(), *size)))
    }

    #[test]
    fn duplicate_slugs_are_stable_and_point_at_the_later_headings() {
        let doc = lmdv_md::parse("# Same\n\n# Same\n\n## Same\n");
        let findings = collect(&doc, None, MAX_IMAGE_BYTES);
        let slugs: Vec<_> = findings
            .iter()
            .filter(|finding| finding.kind == FindingKind::DuplicateSlug)
            .map(|finding| (finding.line, finding.detail.clone()))
            .collect();
        assert_eq!(slugs.len(), 2);
        assert_eq!(slugs[0].0, 2);
        assert_eq!(slugs[1].0, 4);
    }

    #[test]
    fn an_undefined_footnote_comes_from_the_parser() {
        let doc = lmdv_md::parse("Text[^missing].\n");
        let findings = collect(&doc, None, MAX_IMAGE_BYTES);
        assert!(findings.iter().any(|finding| finding.kind == FindingKind::UndefinedFootnote));
    }

    #[test]
    fn a_broken_relative_link_needs_an_inventory_but_never_needs_a_real_file() {
        let doc =
            lmdv_md::parse("[ok](present.md) [bad](gone.md) [web](https://example.com)\n\n![x](assets/pic.png)\n");
        let files = inventory(&[("present.md", 10), ("assets/pic.png", 20)]);
        let findings = collect(&doc, Some(&files), MAX_IMAGE_BYTES);
        let broken: Vec<_> = findings
            .iter()
            .filter(|finding| finding.kind == FindingKind::BrokenLink)
            .map(|finding| finding.detail.as_str())
            .collect();
        assert_eq!(broken, ["gone.md"], "only the missing relative destination is reported");
        assert!(findings.iter().all(|finding| finding.kind != FindingKind::OrphanAsset));
    }

    #[test]
    fn orphan_assets_and_oversized_images_are_found_without_any_files_on_disk() {
        let doc = lmdv_md::parse("![big](assets/big.png)\n");
        let pixels = MAX_IMAGE_PIXELS + 1;
        let files = inventory(&[
            ("assets/big.png", pixels | lmdv_io::diagnostics::IMAGE_PIXELS_FLAG),
            ("assets/unused.png", 3),
        ]);
        let findings = collect(&doc, Some(&files), MAX_IMAGE_BYTES);
        assert!(findings.iter().any(|finding| finding.kind == FindingKind::OversizedImage
            && finding.detail.starts_with("assets/big.png")
            && finding.detail.contains(&format!("{pixels} pixels"))));
        assert!(
            findings
                .iter()
                .any(|finding| finding.kind == FindingKind::OrphanAsset && finding.detail == "assets/unused.png")
        );
    }

    #[test]
    fn findings_are_sorted_and_deduplicated() {
        let doc = lmdv_md::parse("# A\n\n# A\n\n[x](gone.md)\n");
        let first = collect(&doc, Some(&inventory(&[])), MAX_IMAGE_BYTES);
        let second = collect(&doc, Some(&inventory(&[])), MAX_IMAGE_BYTES);
        assert_eq!(first, second);
        assert!(first.windows(2).all(|pair| (pair[0].line, pair[0].kind) <= (pair[1].line, pair[1].kind)));
    }

    #[test]
    fn normalization_ignores_fragments_queries_and_remote_schemes() {
        assert_eq!(normalize("./a/b%20c.md#top"), Some("a/b c.md".to_owned()));
        assert_eq!(normalize("note.md?raw=1"), Some("note.md".to_owned()));
        assert_eq!(normalize("#section"), None);
        assert_eq!(normalize("fn:1"), None);
        assert_eq!(normalize("https://example.com/x.md"), None);
    }
}

// OI-237 regressions live in their own file; wired here so no shared manifest
// or crate root needs a new module declaration.
#[cfg(test)]
#[path = "diagnostics_tests.rs"]
mod diagnostics_tests;
