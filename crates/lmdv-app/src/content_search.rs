//! Pure full-text search over parsed Markdown documents (OI-208).
//!
//! Matching is delegated to [`lmdv_md::MdDoc::find`], the one rule the reader
//! find bar and the headless checks already share: the document's drawn text is
//! searched case-insensitively, so Markdown markers, link destinations and code
//! fence markers never match while code bodies and inline code do. No regex,
//! whole-word matching or accent folding is added here.
//!
//! Each hit keeps the exact source byte range of the match plus a short excerpt
//! of the surrounding source and a 1-based line for opening the hit. `doc` is a
//! stable [`lmdv_core::DocumentId`], so a hit can be activated by bringing its
//! owning tab forward even when the document has no file (pasted/untitled
//! text). [`SearchHit::path_opt`] is `None` for those documents;
//! [`SearchHit::path`] stays an empty `PathBuf` for callers that only ever
//! search file-backed documents.
//!
//! Nothing here does I/O, keeps an index, touches the UI or localizes text — the
//! caller supplies the paths and decides what to do with the results.

/// How many source bytes of context to keep on each side of a match in a
/// snippet. The match itself is never truncated, however long the query is.
const SNIPPET_CONTEXT_BYTES: usize = 48;

/// One match of a full-text query in a parsed document.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    /// The document the match came from. This stable id is what activation uses
    /// to find the owning tab, so pasted documents need no path.
    pub doc: lmdv_core::DocumentId,
    /// The path the caller associated with the document, copied verbatim. Empty
    /// when the document has no file; prefer [`Self::path_opt`] to tell that
    /// apart from a real (if unusual) empty path.
    pub path: std::path::PathBuf,
    /// `Some(path)` for a file-backed document, `None` for pasted/untitled text.
    /// Only used as a fallback when the hit's document is not open here.
    pub path_opt: Option<std::path::PathBuf>,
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
///
/// This is the file-backed entry point and keeps its original signature: every
/// hit has a path. Use [`search_any`] to include untitled/pasted documents.
/// The app now searches all parsed tabs through [`search_any`]; this entry point
/// stays for callers and tests that only have file-backed documents.
#[allow(dead_code)]
pub fn search<'a>(
    docs: impl IntoIterator<Item = (lmdv_core::DocumentId, &'a std::path::Path, &'a lmdv_md::MdDoc)>,
    query: &str,
    max_hits: usize,
) -> Vec<SearchHit> {
    search_any(docs.into_iter().map(|(doc, path, model)| (doc, Some(path), model)), query, max_hits)
}

/// Full-text search over documents that may have no file (OI-220).
///
/// Behaves exactly like [`search`] — same case-insensitive matching, source
/// ranges, snippets, stable document/offset ordering and cap — but accepts an
/// optional path. A `None` path produces a hit with an empty [`SearchHit::path`]
/// and [`SearchHit::path_opt`] set to `None`; its [`SearchHit::doc`] still names
/// the document, so a caller can activate its open tab by id.
pub fn search_any<'a>(
    docs: impl IntoIterator<Item = (lmdv_core::DocumentId, Option<&'a std::path::Path>, &'a lmdv_md::MdDoc)>,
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
                path: path.map_or_else(std::path::PathBuf::new, std::path::Path::to_path_buf),
                path_opt: path.map(std::path::Path::to_path_buf),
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
