//! Pure backlink index over parsed Markdown documents (OI-207).
//!
//! This is the *document* backlink index, distinct from the app's footnote
//! backlinks: it finds `[[wiki]]` spellings and relative Markdown links whose
//! destination names a given document. It is plain data — no file I/O, no
//! worker job, no UI — so it can be built from whatever `MdDoc`s a caller has
//! already parsed and queried from a view.
//!
//! Destinations are normalized by dropping the query and fragment, decoding
//! exactly one percent layer and resolving the remainder lexically against the
//! linking document's own folder ([`lmdv_io::absolute_lexical`]). Paths are
//! compared as written (case-sensitively on every platform), so a link that
//! differs only in case is not a backlink. A wiki link additionally carries a
//! bare-name key, which [`BacklinkIndex::for_target`] matches against the
//! target's stem/title aliases.
//!
//! Source byte ranges are end-exclusive and suitable for click-to-source:
//! Markdown links use the parsed inline's source map (the label as written),
//! wiki links use the `[[…]]` spelling scanned from the raw source, since the
//! Markdown parser does not expose bracket spellings as links.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};

use lmdv_core::DocumentId;
use lmdv_md::{Block, Inline, MdDoc};

/// One document that links to a target document.
#[derive(Clone, Debug, PartialEq)]
pub struct Backlink {
    /// The document the link was found in.
    pub from_doc: DocumentId,
    /// The path that document was parsed from.
    pub from_path: PathBuf,
    /// The destination as written: `./target.md#part`, `[[Wiki Name]]`, …
    pub target: String,
    /// End-exclusive byte range in `from_doc`'s source, for click-to-source.
    pub source: Range<usize>,
}

/// A normalized target: a lexical absolute path or a bare wiki name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TargetKey {
    Path(PathBuf),
    Wiki(String),
}

/// The backlinks of a set of parsed documents, keyed by normalized target.
#[derive(Clone, Debug, Default)]
pub struct BacklinkIndex {
    /// Backlinks in build order, so query results are deterministic.
    links: Vec<Backlink>,
    /// Every normalized target key a backlink answers to, to indices above.
    by_target: HashMap<TargetKey, Vec<usize>>,
}

impl BacklinkIndex {
    /// Indexes the local document links of `docs`.
    ///
    /// The path paired with each document is the one its links resolve from;
    /// it is not read from disk. Wiki-name aliases are supplied later, at query
    /// time, because only the caller knows which names the target answers to.
    pub fn build<'a>(docs: impl IntoIterator<Item = (DocumentId, &'a Path, &'a MdDoc)>) -> Self {
        let mut index = Self::default();
        for (from_doc, from_path, doc) in docs {
            let mut inlines = Vec::new();
            collect_inlines(&doc.blocks, &mut inlines);
            for footnote in &doc.footnotes {
                collect_inlines(&footnote.blocks, &mut inlines);
            }
            for inline in inlines {
                for link in &inline.links {
                    if !is_document_destination(&link.dest) {
                        continue;
                    }
                    // The inline link's range is in rendered text; the source
                    // map turns it back into the label's bytes in the source.
                    let Some(source) = inline.source_map.source_range(link.range.clone()) else {
                        continue;
                    };
                    index.push(from_doc, from_path, link.dest.clone(), source);
                }
            }
            let excluded = excluded_ranges(doc);
            for (target, source) in wiki_links(&doc.source, &excluded) {
                index.push(from_doc, from_path, target, source);
            }
        }
        index
    }

    /// Every document that links to `path`.
    ///
    /// `aliases` are the alternative names the target answers to (its file
    /// stem and title, for example); each one is tried as a wiki name. Results
    /// are in build order and a backlink that answers to more than one key is
    /// returned once.
    pub fn for_target(&self, path: &Path, aliases: &[String]) -> Vec<&Backlink> {
        let mut keys = vec![TargetKey::Path(lmdv_io::absolute_lexical(path))];
        keys.extend(aliases.iter().cloned().map(TargetKey::Wiki));

        let mut found = BTreeSet::new();
        for key in keys {
            if let Some(hits) = self.by_target.get(&key) {
                found.extend(hits.iter().copied());
            }
        }
        found.into_iter().map(|index| &self.links[index]).collect()
    }

    /// Adds one backlink under every key its destination answers to.
    fn push(&mut self, from_doc: DocumentId, from_path: &Path, target: String, source: Range<usize>) {
        let keys = destination_keys(&target, from_path);
        if keys.is_empty() {
            return;
        }
        let index = self.links.len();
        self.links.push(Backlink { from_doc, from_path: from_path.to_path_buf(), target, source });
        for key in keys {
            self.by_target.entry(key).or_default().push(index);
        }
    }
}

/// The normalized keys a destination answers to.
///
/// A wiki spelling gets a bare-name key (matched against aliases) and a path
/// key for its name relative to the linking document. A plain link gets just
/// the path key. Query and fragment are dropped before either is built.
fn destination_keys(dest: &str, from_path: &Path) -> Vec<TargetKey> {
    let (path_text, wiki_name) = match dest.strip_prefix("[[").and_then(|rest| rest.strip_suffix("]]")) {
        Some(inner) => {
            let inner = inner.trim();
            (lmdv_md::url_path_and_fragment(inner).0, Some(inner))
        }
        None => (lmdv_md::url_path_and_fragment(dest).0, None),
    };
    if path_text.is_empty() {
        return Vec::new();
    }

    let decoded = lmdv_md::decode_url_path(path_text);
    let parent = from_path.parent().unwrap_or_else(|| Path::new(""));
    let resolved = lmdv_io::absolute_lexical(&parent.join(decoded.as_ref()));

    let mut keys = vec![TargetKey::Path(resolved)];
    if let Some(name) = wiki_name
        && !name.is_empty()
    {
        keys.push(TargetKey::Wiki(name.to_owned()));
    }
    keys
}

/// Whether a destination names a local document rather than an in-page or
/// external/app-internal target. The scheme check mirrors `links.rs`: a single
/// letter before `:` is a Windows drive, not a scheme.
fn is_document_destination(dest: &str) -> bool {
    if dest.is_empty() || dest.starts_with('#') || dest.starts_with("//") {
        return false;
    }
    if let Some((scheme, _)) = dest.split_once(':')
        && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && !(scheme.len() == 1 && scheme.starts_with(|c: char| c.is_ascii_alphabetic()))
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return false;
    }
    true
}

/// Collects the inlines a block tree holds, in document order.
fn collect_inlines<'a>(blocks: &'a [Block], out: &mut Vec<&'a Inline>) {
    for block in blocks {
        match block {
            Block::Para(inline) | Block::Heading { inline, .. } => out.push(inline),
            Block::List { items, .. } => {
                for item in items {
                    collect_inlines(item, out);
                }
            }
            Block::Quote { blocks, .. } => collect_inlines(blocks, out),
            Block::Table(table) => {
                out.extend(table.head.iter());
                for row in &table.rows {
                    out.extend(row.iter());
                }
            }
            _ => {}
        }
    }
}

/// Scans `source` for `[[…]]` spellings, returning each destination as written
/// and its byte range. `[[TOC]]` is the table-of-contents marker, not a link,
/// and anything inside a code region named by `excluded` is literal source.
fn wiki_links(source: &str, excluded: &[Range<usize>]) -> Vec<(String, Range<usize>)> {
    let mut out = Vec::new();
    let mut rest = source;
    let mut offset = 0usize;
    while let Some(open) = rest.find("[[") {
        let start = offset + open;
        let after_open = start + 2;
        let Some(close_rel) = rest[open + 2..].find("]]") else {
            // An unmatched `[[` cannot hold a link; keep looking after it.
            rest = &rest[open + 2..];
            offset = after_open;
            continue;
        };
        let close = after_open + close_rel;
        let end = close + 2;
        let inner = source[after_open..close].trim();
        if !inner.is_empty()
            && !inner.contains('[')
            && !inner.contains(']')
            && !inner.contains('\n')
            && !inner.eq_ignore_ascii_case("toc")
            && !excluded.iter().any(|skip| skip.start < end && start < skip.end)
        {
            out.push((format!("[[{inner}]]"), start..end));
        }
        rest = &source[end..];
        offset = end;
    }
    out
}

/// Source bytes that hold code rather than prose: fenced and indented code
/// blocks the parser exposes, plus raw backtick/tilde fence regions. The latter
/// also covers fences the parser gives a dedicated block kind (Mermaid, math).
fn excluded_ranges(doc: &MdDoc) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    collect_code_ranges(&doc.blocks, &mut out);
    for footnote in &doc.footnotes {
        collect_code_ranges(&footnote.blocks, &mut out);
    }
    out.extend(fence_ranges(&doc.source));
    out
}

/// Collects the source ranges of `Block::Code` blocks, including ones nested
/// in lists, block quotes and footnote definitions.
fn collect_code_ranges(blocks: &[Block], out: &mut Vec<Range<usize>>) {
    for block in blocks {
        match block {
            Block::Code { source, .. } => out.push(source.clone()),
            Block::List { items, .. } => {
                for item in items {
                    collect_code_ranges(item, out);
                }
            }
            Block::Quote { blocks, .. } => collect_code_ranges(blocks, out),
            _ => {}
        }
    }
}

/// Byte ranges of backtick and tilde fences in `source`, opening line through
/// closing line (or through the end for an unclosed fence). A fence may be
/// indented by at most three spaces; a closing fence repeats the marker at
/// least as many times and carries no other text.
fn fence_ranges(source: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut open: Option<(u8, usize, usize)> = None; // (marker, run length, line start)

    for line in source.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let body = line.trim_end_matches(['\n', '\r']);
        let indent = body.bytes().take_while(|byte| *byte == b' ').count();
        if indent > 3 {
            continue;
        }
        let trimmed = &body[indent..];
        let marker = trimmed.as_bytes().first().copied().unwrap_or(0);
        if !matches!(marker, b'`' | b'~') {
            continue;
        }
        let run = trimmed.bytes().take_while(|byte| *byte == marker).count();
        if run < 3 {
            continue;
        }
        let rest = trimmed[run..].trim();
        match open {
            None => {
                // A backtick fence's info string may not contain a backtick.
                if marker == b'`' && rest.contains('`') {
                    continue;
                }
                open = Some((marker, run, line_start));
            }
            Some((open_marker, open_run, start)) => {
                if marker == open_marker && run >= open_run && rest.is_empty() {
                    out.push(start..line_start + line.len());
                    open = None;
                }
            }
        }
    }
    if let Some((_, _, start)) = open {
        out.push(start..source.len());
    }
    out
}
