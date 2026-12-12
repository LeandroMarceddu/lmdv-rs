//! Pure helpers for copying a `file.md#section` anchor link from a heading
//! (OI-204).
//!
//! The fragment side follows the L-11 grammar already used when a link's
//! `#section` is resolved: a heading title is folded to word characters and
//! hyphens. The file side uses only the path's final component — the parent
//! directory never leaks into a copied link — and is percent-encoded so a
//! space, `%`, `#` or `?` in a name cannot be read as the fragment separator,
//! an escape or a query.
//!
//! Nothing here touches the filesystem, the UI or i18n: both functions are
//! pure string transforms. Deduplicating two headings that slug to the same
//! text is the parser's job (`lmdv_md`'s `Slugger`), not this helper's.

/// The L-11 fragment text for a heading: word characters and `_` are kept,
/// ASCII capitals are lowered, runs of spaces/punctuation become one `-`, and
/// leading/trailing `-` are trimmed. An empty result falls back to `section`.
///
/// "Word character" is the app's `[\p{L}\p{M}\p{N}]` set
/// ([`crate::word_boundary::is_word_char`]), so combining marks stay attached
/// to their base letter. A literal `-` is preserved between words, which is
/// why `a - b` keeps three hyphens while `a   b` collapses to one.
pub fn heading_slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_separator = false;
    for ch in text.chars() {
        if crate::word_boundary::is_word_char(ch) || ch == '_' {
            if pending_separator {
                out.push('-');
                pending_separator = false;
            }
            out.push(if ch.is_ascii_uppercase() { ch.to_ascii_lowercase() } else { ch });
        } else if ch == '-' {
            // A written hyphen is a kept character, but it also closes any
            // pending space/punctuation run before it.
            if pending_separator {
                out.push('-');
                pending_separator = false;
            }
            out.push('-');
        } else {
            // Space, other punctuation or a symbol: part of one separator run.
            pending_separator = true;
        }
    }
    // A trailing run is dropped rather than emitted, then leading/trailing
    // hyphens (written or generated) are trimmed.
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() { "section".to_owned() } else { trimmed.to_owned() }
}

/// The destination of a copied heading link: `file.md#section`.
///
/// Only `path`'s file name is used; the parent path is intentionally dropped.
/// The name is percent-encoded with the same safe set the app uses for
/// Markdown link destinations, so `#` and `?` in a name cannot split the
/// grammar and `%` cannot become a stray escape. The fragment is
/// [`heading_slug`]'s output: it already contains only word characters, `_`
/// and `-`, so it needs no further escaping.
///
/// When there is no file name (an untitled document, a root or a path ending
/// in `..`), there is no file to name, so the result is the fragment-only link
/// `#section` — a same-document anchor.
pub fn anchor_link(path: &std::path::Path, heading_text: &str) -> String {
    let slug = heading_slug(heading_text);
    match path.file_name() {
        Some(name) => format!("{}#{}", encode_name(&name.to_string_lossy()), slug),
        None => format!("#{slug}"),
    }
}

/// Percent-encodes one file name. RFC 3986's unreserved set and the sub-delims
/// stay literal (matching `browser::encode_uri_path`); everything else —
/// notably `%`, `#`, `?`, whitespace, `[`, `]` and every non-ASCII byte —
/// takes `%XX` with upper-case hex.
fn encode_name(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    const LITERAL: &[u8] = b"-._~!$&'()*+,;=:@";
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || LITERAL.contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}
