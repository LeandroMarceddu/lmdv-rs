//! Pure full-text search over parsed Markdown documents (OI-208).
//!
//! Matching is delegated to [`lmdv_md::MdDoc::find`], the one rule the reader
//! find bar and the headless checks already share: the document's drawn text is
//! searched case-insensitively, so Markdown markers, link destinations and code
//! fence markers never match while code bodies and inline code do. No regex,
//! whole-word matching or accent folding is added here.
//!
//! Each hit keeps the exact source byte range of the match plus a short excerpt
//! of the surrounding source and a 1-based line for opening the hit. Nothing
//! here does I/O, keeps an index, touches the UI or localizes text — the caller
//! supplies the paths and decides what to do with the results.

/// How many source bytes of context to keep on each side of a match in a
/// snippet. The match itself is never truncated, however long the query is.
const SNIPPET_CONTEXT_BYTES: usize = 48;

/// One match of a full-text query in a parsed document.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    /// The document the match came from.
    pub doc: lmdv_core::DocumentId,
    /// The path the caller associated with the document, copied verbatim.
    pub path: std::path::PathBuf,
    /// 1-based source line of the match's first byte.
    pub line: usize,
    /// A short excerpt of the source around the match, with the match intact.
    pub snippet: String,
    /// The exact byte range of the match in the document's source.
    pub source: std::ops::Range<usize>,
}

/// Case-insensitive full-text search across `docs`.
///
/// Hits are sorted stably by document id, then by source offset within that
/// document, so the result does not depend on the order the caller supplied the
/// documents in. `max_hits` caps the returned list (after sorting); `0` means
/// unlimited. Empty or whitespace-only queries yield no hits, and non-empty
/// queries are passed to [`lmdv_md::MdDoc::find`] verbatim — no trimming,
/// normalization or other rewriting.
pub fn search<'a>(
    docs: impl IntoIterator<Item = (lmdv_core::DocumentId, &'a std::path::Path, &'a lmdv_md::MdDoc)>,
    query: &str,
    max_hits: usize,
) -> Vec<SearchHit> {
    if query.trim().is_empty() {
        return Vec::new();
    }

    let mut hits = Vec::new();
    for (doc, path, model) in docs {
        for source in model.find(query) {
            hits.push(SearchHit {
                doc,
                path: path.to_path_buf(),
                line: model.line_of(source.start) + 1,
                snippet: snippet(&model.source, &source),
                source,
            });
        }
    }

    // `sort_by` is stable: exact ties keep the caller's order.
    hits.sort_by_key(|hit| (hit.doc, hit.source.start));
    if max_hits > 0 {
        hits.truncate(max_hits);
    }
    hits
}

/// A bounded excerpt of `source` around `range`, snapped to UTF-8 boundaries.
///
/// The window starts `SNIPPET_CONTEXT_BYTES` before the match and ends that far
/// after it, clamped to the source and widened to whole characters. Since the
/// match's own bytes sit inside the window, the matched text is always intact.
fn snippet(source: &str, range: &std::ops::Range<usize>) -> String {
    let mut start = range.start.saturating_sub(SNIPPET_CONTEXT_BYTES);
    while start > 0 && !source.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = range.end.saturating_add(SNIPPET_CONTEXT_BYTES).min(source.len());
    while end < source.len() && !source.is_char_boundary(end) {
        end += 1;
    }
    source[start..end].to_owned()
}
