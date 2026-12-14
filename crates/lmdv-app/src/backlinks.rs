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
use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use lmdv_core::DocumentId;
use lmdv_md::{Block, Inline, InlineStyle, MdDoc};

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

// ---- OI-244: pure link rewriting for rename/move -------------------------

/// One document's rewritten source and how many link spellings changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRewrite {
    pub text: String,
    pub replacements: usize,
}

/// One unopened folder file that links to the document being moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkFileReport {
    pub path: PathBuf,
    pub links: usize,
}

/// Rewrites every relative Markdown destination and `[[wiki]]` spelling in
/// `source` that points at `old_path` so it points at `new_path` instead.
///
/// The linking document lives at `from_path`: relative spellings are resolved
/// from its folder and rewritten relative to it again, preserving a `?query`,
/// a `#fragment` and a `[[name|alias]]` suffix as written. `aliases` are extra
/// bare wiki names that answer to the target (its stem is always included).
/// Destinations inside fenced, indented and inline code are left literal.
pub fn rewrite_links_for_move(
    source: &str,
    from_path: &Path,
    old_path: &Path,
    new_path: &Path,
    aliases: &[String],
) -> LinkRewrite {
    let from_abs = lmdv_io::absolute_lexical(from_path);
    let old_abs = lmdv_io::absolute_lexical(old_path);
    let new_abs = lmdv_io::absolute_lexical(new_path);
    let from_dir = from_abs.parent().unwrap_or_else(|| Path::new("/"));
    let doc = lmdv_md::parse(source);
    let excluded = excluded_ranges_with_inline(&doc);
    let mut replacements: Vec<(Range<usize>, String)> = Vec::new();
    let mut count = 0usize;

    for range in markdown_destinations(source, &excluded) {
        let raw = &source[range.clone()];
        if let Some(rewritten) = rewrite_markdown_destination(raw, from_dir, &old_abs, &new_abs)
            && rewritten != raw
        {
            replacements.push((range, rewritten));
            count += 1;
        }
    }

    let mut wiki_aliases: Vec<String> = aliases.to_vec();
    if let Some(stem) = old_abs.file_stem().map(|stem| stem.to_string_lossy().into_owned())
        && !wiki_aliases.iter().any(|alias| alias == &stem)
    {
        wiki_aliases.push(stem);
    }
    for (target, range) in wiki_links(source, &excluded) {
        let inner = target.strip_prefix("[[").and_then(|rest| rest.strip_suffix("]]")).unwrap_or(&target);
        if let Some(rewritten) = rewrite_wiki_inner(inner, from_dir, &old_abs, &new_abs, &wiki_aliases)
            && rewritten != target
        {
            replacements.push((range, rewritten));
            count += 1;
        }
    }

    if count == 0 {
        return LinkRewrite { text: source.to_owned(), replacements: 0 };
    }
    replacements.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(source.len() + 16);
    let mut cursor = 0usize;
    let mut applied = 0usize;
    for (range, replacement) in replacements {
        if range.start < cursor || range.end > source.len() {
            continue;
        }
        out.push_str(&source[cursor..range.start]);
        out.push_str(&replacement);
        cursor = range.end;
        applied += 1;
    }
    out.push_str(&source[cursor..]);
    LinkRewrite { text: out, replacements: applied }
}

/// Rewrites the moved document's own relative links and `[[wiki]]` names so
/// they keep resolving to the same targets from `new_path`'s folder.
///
/// Internal `#fragment` links, absolute paths and external destinations are
/// left untouched. A self-link that pointed at `old_path` follows the file to
/// `new_path`. The count is the number of spellings that actually changed.
pub fn rewrite_moved_document_links(source: &str, old_path: &Path, new_path: &Path) -> LinkRewrite {
    let old_abs = lmdv_io::absolute_lexical(old_path);
    let new_abs = lmdv_io::absolute_lexical(new_path);
    let old_dir = old_abs.parent().unwrap_or_else(|| Path::new("/"));
    let new_dir = new_abs.parent().unwrap_or_else(|| Path::new("/"));
    let doc = lmdv_md::parse(source);
    let excluded = excluded_ranges_with_inline(&doc);
    let mut replacements: Vec<(Range<usize>, String)> = Vec::new();
    let mut count = 0usize;

    for range in markdown_destinations(source, &excluded) {
        let raw = &source[range.clone()];
        if let Some(rewritten) = rewrite_moved_markdown_destination(raw, old_dir, new_dir, &old_abs, &new_abs)
            && rewritten != raw
        {
            replacements.push((range, rewritten));
            count += 1;
        }
    }
    for (target, range) in wiki_links(source, &excluded) {
        let inner = target.strip_prefix("[[").and_then(|rest| rest.strip_suffix("]]")).unwrap_or(&target);
        if let Some(rewritten) = rewrite_moved_wiki_inner(inner, old_dir, new_dir, &old_abs, &new_abs)
            && rewritten != target
        {
            replacements.push((range, rewritten));
            count += 1;
        }
    }
    if count == 0 {
        return LinkRewrite { text: source.to_owned(), replacements: 0 };
    }
    replacements.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(source.len() + 16);
    let mut cursor = 0usize;
    let mut applied = 0usize;
    for (range, replacement) in replacements {
        if range.start < cursor || range.end > source.len() {
            continue;
        }
        out.push_str(&source[cursor..range.start]);
        out.push_str(&replacement);
        cursor = range.end;
        applied += 1;
    }
    out.push_str(&source[cursor..]);
    LinkRewrite { text: out, replacements: applied }
}

fn rewrite_moved_markdown_destination(
    raw: &str,
    old_dir: &Path,
    new_dir: &Path,
    old_abs: &Path,
    new_abs: &Path,
) -> Option<String> {
    if raw.is_empty() || raw.starts_with('#') || !is_document_destination(raw) {
        return None;
    }
    let cut = raw.find(['?', '#']).unwrap_or(raw.len());
    let path_part = &raw[..cut];
    let suffix = &raw[cut..];
    if path_part.is_empty() {
        return None;
    }
    let decoded = lmdv_md::decode_url_path(path_part);
    let decoded = decoded.as_ref();
    if decoded.is_empty() || decoded.starts_with('/') || decoded.starts_with('\\') || decoded.contains('\0') {
        return None;
    }
    let bytes = decoded.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    let resolved = lmdv_io::absolute_lexical(&old_dir.join(decoded));
    let target = if resolved == old_abs { new_abs.to_path_buf() } else { resolved };
    let mut spelled = relative_path(new_dir, &target);
    if path_part.starts_with("./") && !spelled.starts_with("../") && !spelled.starts_with("./") {
        spelled.insert_str(0, "./");
    }
    Some(format!("{}{}", encode_link_path(&spelled), suffix))
}

fn rewrite_moved_wiki_inner(
    inner: &str,
    old_dir: &Path,
    new_dir: &Path,
    old_abs: &Path,
    new_abs: &Path,
) -> Option<String> {
    let cut = inner.find(['|', '#']).unwrap_or(inner.len());
    let name = inner[..cut].trim();
    let suffix = &inner[cut..];
    if name.is_empty()
        || name.starts_with('/')
        || name.starts_with('\\')
        || name.contains('\0')
        || name.contains("://")
        || name.starts_with("mailto:")
        || name.starts_with("file:")
    {
        return None;
    }
    let decoded = lmdv_md::decode_url_path(name);
    let decoded = decoded.as_ref();
    if decoded.is_empty() || decoded.starts_with('/') || decoded.starts_with('\\') || decoded.contains('\0') {
        return None;
    }
    let resolved = lmdv_io::absolute_lexical(&old_dir.join(decoded));
    let target = if resolved == old_abs { new_abs.to_path_buf() } else { resolved };
    let mut spelled = relative_path(new_dir, &target);
    if name.starts_with("./") && !spelled.starts_with("../") && !spelled.starts_with("./") {
        spelled.insert_str(0, "./");
    }
    Some(format!("[[{}{}]]", encode_link_path(&spelled), suffix))
}

/// Rewrites one Markdown destination spelling (without `<`/`>`), or returns
/// `None` when it does not point at the old path.
fn rewrite_markdown_destination(raw: &str, from_dir: &Path, old_abs: &Path, new_abs: &Path) -> Option<String> {
    if raw.is_empty() || raw.starts_with('#') || !is_document_destination(raw) {
        return None;
    }
    let cut = raw.find(['?', '#']).unwrap_or(raw.len());
    let path_part = &raw[..cut];
    let suffix = &raw[cut..];
    if path_part.is_empty() {
        return None;
    }
    let decoded = lmdv_md::decode_url_path(path_part);
    let decoded = decoded.as_ref();
    if decoded.is_empty() || decoded.starts_with('/') || decoded.starts_with('\\') || decoded.contains('\0') {
        return None;
    }
    let resolved = lmdv_io::absolute_lexical(&from_dir.join(decoded));
    if resolved != old_abs {
        return None;
    }
    let mut spelled = relative_path(from_dir, new_abs);
    if path_part.starts_with("./") && !spelled.starts_with("../") && !spelled.starts_with("./") {
        spelled.insert_str(0, "./");
    }
    Some(format!("{}{}", encode_link_path(&spelled), suffix))
}

/// Rewrites one `[[inner]]` spelling, preserving `#fragment` and `|alias`.
fn rewrite_wiki_inner(
    inner: &str,
    from_dir: &Path,
    old_abs: &Path,
    new_abs: &Path,
    aliases: &[String],
) -> Option<String> {
    let cut = inner.find(['|', '#']).unwrap_or(inner.len());
    let name = inner[..cut].trim();
    let suffix = &inner[cut..];
    if name.is_empty() {
        return None;
    }
    let decoded = lmdv_md::decode_url_path(name);
    let decoded = decoded.as_ref();
    let resolved = (!decoded.is_empty() && !decoded.starts_with('/') && !decoded.starts_with('\\'))
        .then(|| lmdv_io::absolute_lexical(&from_dir.join(decoded)));
    let path_match = resolved.as_deref() == Some(old_abs);
    let alias_match = aliases.iter().any(|alias| alias == name);
    if !path_match && !alias_match {
        return None;
    }
    let path_style = path_match && (name.contains('/') || Path::new(name).extension().is_some());
    let new_name = if path_style {
        let mut relative = relative_path(from_dir, new_abs);
        if Path::new(name).extension().is_none() {
            relative = strip_markdown_extension(&relative);
        }
        if name.starts_with("./") && !relative.starts_with("../") && !relative.starts_with("./") {
            relative.insert_str(0, "./");
        }
        encode_link_path(&relative)
    } else {
        new_abs.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
    };
    if new_name.is_empty() {
        return None;
    }
    Some(format!("[[{new_name}{suffix}]]"))
}

fn strip_markdown_extension(path: &str) -> String {
    match path.rsplit_once('.') {
        Some((stem, extension))
            if !stem.is_empty()
                && lmdv_io::tree::MARKDOWN_EXTENSIONS.iter().any(|known| extension.eq_ignore_ascii_case(known)) =>
        {
            stem.to_owned()
        }
        _ => path.to_owned(),
    }
}

/// The slash-separated relative spelling from `from_dir` to `target`.
fn relative_path(from_dir: &Path, target: &Path) -> String {
    let from: Vec<Component<'_>> = from_dir.components().collect();
    let to: Vec<Component<'_>> = target.components().collect();
    let mut common = 0usize;
    while common < from.len() && common < to.len() && from[common] == to[common] {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for component in &from[common..] {
        if matches!(component, Component::Normal(_)) {
            parts.push("..".to_owned());
        }
    }
    for component in &to[common..] {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::ParentDir => parts.push("..".to_owned()),
            _ => {}
        }
    }
    parts.join("/")
}

/// Percent-encodes a link path while keeping `/` separators readable.
fn encode_link_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for &byte in path.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The source ranges of every inline and reference Markdown destination,
/// excluding code regions. A destination inside `<…>` excludes the angles.
fn markdown_destinations(source: &str, excluded: &[Range<usize>]) -> Vec<Range<usize>> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < len {
        if let Some(end) = excluded_containing(excluded, index) {
            index = end;
            continue;
        }
        if bytes[index] == b'[' {
            if let Some((range, after)) = reference_definition_destination(source, index) {
                out.push(range);
                index = after.max(index + 1);
                continue;
            }
            if let Some(close) = label_end(source, index + 1)
                && close + 1 < len
                && bytes[close + 1] == b'('
                && let Some((range, after)) = inline_destination(source, close + 2)
            {
                out.push(range);
                index = after.max(close + 2);
                continue;
            }
        }
        index += 1;
    }
    out
}

fn excluded_containing(excluded: &[Range<usize>], index: usize) -> Option<usize> {
    excluded.iter().find(|range| range.start <= index && index < range.end).map(|range| range.end)
}

fn label_end(source: &str, start: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    let mut index = start;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index = (index + 2).min(bytes.len()),
            b'[' => {
                depth += 1;
                index += 1;
            }
            b']' => {
                if depth == 0 {
                    return Some(index);
                }
                depth -= 1;
                index += 1;
            }
            b'\n' => return None,
            _ => index += 1,
        }
    }
    None
}

fn inline_destination(source: &str, start: usize) -> Option<(Range<usize>, usize)> {
    let bytes = source.as_bytes();
    let mut index = start;
    while index < bytes.len() && matches!(bytes[index], b' ' | b'\t' | b'\r' | b'\n') {
        index += 1;
    }
    if index >= bytes.len() || bytes[index] == b')' {
        return None;
    }
    if bytes[index] == b'<' {
        let dest_start = index + 1;
        let mut cursor = dest_start;
        while cursor < bytes.len() {
            match bytes[cursor] {
                b'\\' => cursor = (cursor + 2).min(bytes.len()),
                b'>' => return Some((dest_start..cursor, cursor + 1)),
                b'\n' | b'\r' => return None,
                _ => cursor += 1,
            }
        }
        return None;
    }
    let dest_start = index;
    let mut depth = 0usize;
    let mut cursor = index;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'\\' => cursor = (cursor + 2).min(bytes.len()),
            b'(' => {
                depth += 1;
                cursor += 1;
            }
            b')' if depth == 0 => break,
            b')' => {
                depth -= 1;
                cursor += 1;
            }
            b' ' | b'\t' | b'\r' | b'\n' => break,
            _ => cursor += 1,
        }
    }
    (cursor > dest_start).then_some((dest_start..cursor, cursor))
}

fn reference_definition_destination(source: &str, index: usize) -> Option<(Range<usize>, usize)> {
    let bytes = source.as_bytes();
    let line_start = source[..index].rfind('\n').map_or(0, |newline| newline + 1);
    let prefix = &source[line_start..index];
    if prefix.len() > 3 || !prefix.bytes().all(|byte| byte == b' ') {
        return None;
    }
    let close = label_end(source, index + 1)?;
    let mut cursor = close + 1;
    while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t') {
        cursor += 1;
    }
    if cursor >= bytes.len() || bytes[cursor] != b':' {
        return None;
    }
    cursor += 1;
    while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t') {
        cursor += 1;
    }
    inline_destination(source, cursor)
}

/// The existing code-block ranges plus the parser's inline code spans.
fn excluded_ranges_with_inline(doc: &MdDoc) -> Vec<Range<usize>> {
    let mut out = excluded_ranges(doc);
    let mut inlines = Vec::new();
    collect_inlines(&doc.blocks, &mut inlines);
    for footnote in &doc.footnotes {
        collect_inlines(&footnote.blocks, &mut inlines);
    }
    for inline in inlines {
        for span in &inline.spans {
            if span.style == InlineStyle::Code
                && let Some(range) = inline.source_map.source_range(span.range.clone())
            {
                out.push(range);
            }
        }
    }
    out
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
