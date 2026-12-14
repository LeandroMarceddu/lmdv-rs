//! Pure slide model for presentation mode (OI-214).
//!
//! This module only decides where a document is cut into slides; the
//! orchestrator owns the full-screen window, the key handling and the drawing
//! of each slide's source slice. There is no I/O, UI or localization here.
//!
//! Boundaries, in order of preference:
//!
//! 1. a **top-level thematic break** (`---`, `***` or `___`) — the break is a
//!    separator and belongs to no slide;
//! 2. a **top-level level-1 heading**, when there is no thematic break — the
//!    heading starts the slide it introduces;
//! 3. otherwise the whole document is one slide.
//!
//! A thematic break nested in a quote is a `Rule` inside `Block::Quote`, so it
//! never reaches the top-level scan and never splits. Likewise an `H1` inside
//! a quote is not a top-level `Block::Heading`. Each slide records the first
//! heading found in its range, so a click can jump back to that source byte.

use lmdv_md::{Block, MdDoc};

/// One full-screen slide built from a slice of the document source.
#[derive(Clone, Debug, PartialEq)]
pub struct Slide {
    /// Plain text of the first heading inside the slide, empty when none.
    pub title: String,
    /// The slide's source byte range, end exclusive.
    pub source: std::ops::Range<usize>,
    /// The first heading's source byte range, for click-to-source.
    pub heading_source: Option<std::ops::Range<usize>>,
    /// The half-open range of top-level block indices this slide displays.
    ///
    /// The renderer draws the slide from the whole document model limited to
    /// this range (OI-235), so a footnote defined on another slide still
    /// resolves. `source` stays the byte range used by "Go to source".
    pub blocks: std::ops::Range<usize>,
}

/// Split `doc` into slides, preserving source order. Always returns at least
/// one slide, even for an empty document.
pub fn split(doc: &MdDoc) -> Vec<Slide> {
    let rules: Vec<usize> = doc
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| matches!(block, Block::Rule).then_some(index))
        .collect();

    let groups = if !rules.is_empty() {
        // A thematic break separates two slides and is not part of either.
        block_groups(doc.blocks.len(), &rules, true)
    } else {
        let h1: Vec<usize> = doc
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| match block {
                Block::Heading { heading, .. } => {
                    doc.headings.get(*heading).is_some_and(|h| h.level == 1).then_some(index)
                }
                _ => None,
            })
            .collect();
        if h1.is_empty() {
            // No boundary of either kind: one slide for the whole document.
            (0..1).map(|_| 0..doc.blocks.len()).collect()
        } else {
            // The heading belongs to the slide it starts.
            block_groups(doc.blocks.len(), &h1, false)
        }
    };

    if groups.is_empty() {
        vec![slide_for(doc, 0..doc.blocks.len())]
    } else {
        groups.into_iter().map(|group| slide_for(doc, group)).collect()
    }
}

/// A step forward, clamped to the last slide; never wraps. An out-of-range
/// index (or an empty presentation) collapses to the last valid index, or 0
/// when `count` is 0.
pub fn next(index: usize, count: usize) -> usize {
    index.saturating_add(1).min(count.saturating_sub(1))
}

/// A step back, clamped to the first slide; never wraps. An out-of-range
/// index collapses to the last valid index before stepping, so the result is
/// always in `0..count` (or 0 when `count` is 0).
pub fn previous(index: usize, count: usize) -> usize {
    index.saturating_sub(1).min(count.saturating_sub(1))
}

/// Half-open ranges of top-level block indices separated by `boundaries`.
///
/// With `skip_boundary`, a boundary block is a rule that is dropped (the next
/// group starts after it); otherwise it is an H1 that opens the next group.
fn block_groups(block_count: usize, boundaries: &[usize], skip_boundary: bool) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for &boundary in boundaries {
        if boundary >= block_count {
            break;
        }
        if boundary > start {
            out.push(start..boundary);
        }
        start = if skip_boundary { boundary + 1 } else { boundary };
    }
    if start < block_count {
        out.push(start..block_count);
    }
    out
}

/// Build one slide from a half-open range of top-level block indices.
fn slide_for(doc: &MdDoc, group: std::ops::Range<usize>) -> Slide {
    // The first group owns everything before the first block (front matter,
    // leading blank lines); the last owns everything after the last block.
    let start = if group.start == 0 {
        0
    } else {
        doc.block_spans.get(group.start).map_or(0, |span| span.source.start).min(doc.source.len())
    };
    let end = if group.end == doc.blocks.len() {
        doc.source.len()
    } else {
        doc.block_spans.get(group.end).map_or(doc.source.len(), |span| span.source.start).min(doc.source.len())
    };
    let source = start..end.max(start);

    let mut title = String::new();
    let mut heading_source = None;
    for index in group.clone() {
        if let Block::Heading { heading, .. } = &doc.blocks[index]
            && let Some(found) = doc.headings.get(*heading)
        {
            title = found.text.clone();
            heading_source = Some(
                doc.block_spans
                    .get(index)
                    .map(|span| bounded(span.source.clone(), doc.source.len()))
                    .unwrap_or_default(),
            );
            break;
        }
    }

    Slide { title, source, heading_source, blocks: group }
}

/// Clamp a source range to the document, keeping its ends ordered.
fn bounded(mut range: std::ops::Range<usize>, len: usize) -> std::ops::Range<usize> {
    range.end = range.end.min(len);
    range.start = range.start.min(range.end);
    range
}
