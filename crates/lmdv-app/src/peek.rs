//! Pure preview extraction for hovering a local Markdown link (OI-209).
//!
//! The peek reads the parsed model, never the raw source: Markdown markers,
//! link destinations, formulas and diagram source are absent from the drawn
//! text it walks. Nothing here opens a tab, touches I/O, builds UI or localizes
//! text — the caller decides when and how to show the card.

use lmdv_md::{Block, MdDoc, OBJECT_CHAR};

/// The longest summary the card keeps, in characters (not bytes).
const SUMMARY_CHARS: usize = 160;

/// The heading and opening paragraph a link's target shows on hover (OI-209).
#[derive(Clone, Debug, PartialEq)]
pub struct Peek {
    /// The first heading's plain text, empty when the document has no heading.
    pub title: String,
    /// The first non-empty paragraph after the heading, capped at
    /// [`SUMMARY_CHARS`] characters with no ellipsis.
    pub summary: String,
    /// The heading's 1-based source line, or 1 when there is no heading.
    pub line: usize,
}

/// Extract the hover preview of `doc`.
///
/// Only top-level paragraphs after the first heading count: a code fence,
/// table, quote or list between them is not a paragraph and its source is not
/// copied into the summary. A paragraph made only of objects (an image or a
/// formula) has no plain text and is skipped as well. With no heading, the
/// first paragraph of the document is used.
pub fn from_doc(doc: &MdDoc) -> Peek {
    let heading = doc.headings.first();
    let title = heading.map(|heading| plain(&heading.text)).unwrap_or_default();
    let line = heading.map_or(1, |heading| heading.line + 1);
    // A footnote-definition heading has no document block (`usize::MAX`);
    // saturating keeps the skip bounded instead of overflowing.
    let start = heading.map_or(0, |heading| heading.block.saturating_add(1));

    let mut summary = String::new();
    for block in doc.blocks.iter().skip(start) {
        if let Block::Para(inline) = block {
            let text = plain(&inline.text);
            let text = text.trim();
            if !text.is_empty() {
                summary = text.chars().take(SUMMARY_CHARS).collect();
                break;
            }
        }
    }

    Peek { title, summary, line }
}

/// The drawn text with object placeholders removed.
///
/// [`lmdv_md::Inline::text`] already holds no Markdown markers and no link
/// destinations; images, math and checkboxes are `U+FFFC` placeholders, which
/// are not prose and must not leak into the card.
fn plain(text: &str) -> String {
    text.chars().filter(|ch| *ch != OBJECT_CHAR).collect()
}
