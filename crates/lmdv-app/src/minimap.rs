//! Pure document-structure minimap model (OI-203).
//!
//! [`marks`] turns a parsed [`MdDoc`] into the ticks a minimap draws on the
//! article scrollbar: headings with their level, live task checkboxes, GFM
//! tables and code blocks. Find ticks are deliberately *not* produced here;
//! the orchestrator appends [`MinimapKind::Find`] marks when the reader's find
//! bar has matches.
//!
//! This module is data only: no Rune element, no layout, no I/O and no new
//! strings. `y` is a linear source-line fraction of `content_height`, and
//! [`hit_test`] maps a pointer back to the nearest tick. Drawing the strip and
//! wiring it to the article's scroll belong to the caller.

use std::ops::Range;

use lmdv_md::{Block, Inline, InlineObjectKind, MdDoc};

/// What a minimap tick stands for. [`MinimapKind::Heading`] carries the 1..=6
/// Markdown level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinimapKind {
    Heading(u8),
    Task,
    Table,
    Code,
    Find,
}

/// One tick on the minimap strip.
///
/// `y` is in the same units as the `content_height` given to [`marks`];
/// `source` is the source range the tick navigates to; `block_key` is the
/// top-level block key the tick belongs to (`b0`, `b1`, …), inherited by
/// nested blocks.
#[derive(Clone, Debug, PartialEq)]
pub struct MinimapMark {
    pub kind: MinimapKind,
    pub block_key: String,
    pub y: f32,
    pub source: Range<usize>,
}

/// How close a pointer may be to a tick before it counts as a hit.
pub(crate) const HIT_TOLERANCE: f32 = 8.0;

/// The ticks of `doc`, sorted by `y` and then source position.
///
/// A tick's `y` is `line / line_count * content_height`, where `line` is the
/// 0-based source line of the tick's `source.start` and `line_count` includes
/// the empty line after a trailing newline. Degenerate heights produce ticks
/// at `y == 0` rather than dropping them.
pub fn marks(doc: &MdDoc, content_height: f32) -> Vec<MinimapMark> {
    let height = if content_height.is_finite() { content_height.max(0.0) } else { 0.0 };
    let lines = doc.line_count().max(1);
    let mut out = Vec::new();

    // The heading table is the single source of truth for headings: walking
    // the block tree would see a quoted or listed heading again through its
    // container, and footnote headings have no top-level block of their own.
    let footnote_key = doc
        .blocks
        .iter()
        .position(|block| matches!(block, Block::FootnoteDefs))
        .and_then(|index| doc.block_key(index))
        .unwrap_or("footnotes")
        .to_owned();
    for heading in &doc.headings {
        let (key, source) = match doc.block_spans.get(heading.block) {
            Some(span) => (span.key.clone(), span.source.clone()),
            None => (footnote_key.clone(), line_range(doc, heading.line)),
        };
        push(&mut out, doc, MinimapKind::Heading(heading.level), &key, source, height, lines);
    }

    for (index, block) in doc.blocks.iter().enumerate() {
        let key = doc.block_key(index).unwrap_or("").to_owned();
        let anchor = doc.block_spans.get(index).map(|span| &span.source);
        walk(doc, block, &key, anchor, &mut out, height, lines);
    }
    // Footnote bodies are drawn after every top-level block, in the generated
    // footnote section. Their headings are already in `doc.headings`; their
    // tasks, tables and code belong to that section's key.
    for footnote in &doc.footnotes {
        for block in &footnote.blocks {
            walk(doc, block, &footnote_key, Some(&footnote.source), &mut out, height, lines);
        }
    }

    out.sort_by(|a, b| {
        a.y.total_cmp(&b.y)
            .then_with(|| a.source.start.cmp(&b.source.start))
            .then_with(|| kind_rank(a.kind).cmp(&kind_rank(b.kind)))
    });
    out
}

fn walk(
    doc: &MdDoc,
    block: &Block,
    key: &str,
    anchor: Option<&Range<usize>>,
    out: &mut Vec<MinimapMark>,
    height: f32,
    lines: usize,
) {
    match block {
        Block::Para(inline) => tasks(doc, inline, key, anchor, out, height, lines),
        Block::Code { source, .. } => push(out, doc, MinimapKind::Code, key, source.clone(), height, lines),
        Block::Table(table) => {
            push(out, doc, MinimapKind::Table, key, table.source.clone(), height, lines);
            // A GFM cell can carry a checkbox object; keep it as its own tick.
            for cell in &table.head {
                tasks(doc, cell, key, Some(&table.source), out, height, lines);
            }
            for row in &table.rows {
                for cell in row {
                    tasks(doc, cell, key, Some(&table.source), out, height, lines);
                }
            }
        }
        Block::List { items, .. } => {
            for item in items {
                for inner in item {
                    walk(doc, inner, key, anchor, out, height, lines);
                }
            }
        }
        Block::Quote { blocks, .. } => {
            for inner in blocks {
                walk(doc, inner, key, anchor, out, height, lines);
            }
        }
        // Headings come from the heading table. Mermaid, math, raw HTML,
        // images, rules, the TOC placeholder and the footnote section have no
        // task/table/fence tick of their own here.
        Block::Heading { .. }
        | Block::Mermaid { .. }
        | Block::MathBlock { .. }
        | Block::HtmlBlock(_)
        | Block::Image(_)
        | Block::Rule
        | Block::Toc
        | Block::FootnoteDefs => {}
    }
}

fn tasks(
    doc: &MdDoc,
    inline: &Inline,
    key: &str,
    anchor: Option<&Range<usize>>,
    out: &mut Vec<MinimapMark>,
    height: f32,
    lines: usize,
) {
    for object in &inline.objects {
        if !matches!(&object.kind, InlineObjectKind::TaskCheckbox { .. }) {
            continue;
        }
        let source = inline
            .source_map
            .source_range(object.range.clone())
            .filter(|range| range.start <= range.end && range.end <= doc.source.len())
            .unwrap_or_else(|| line_range(doc, doc.line_of(anchor.map_or(0, |range| range.start))));
        push(out, doc, MinimapKind::Task, key, source, height, lines);
    }
}

fn push(
    out: &mut Vec<MinimapMark>,
    doc: &MdDoc,
    kind: MinimapKind,
    key: &str,
    source: Range<usize>,
    height: f32,
    lines: usize,
) {
    let line = doc.line_of(source.start.min(doc.source.len())).min(lines.saturating_sub(1));
    let y = ((line as f32 / lines as f32) * height).clamp(0.0, height);
    out.push(MinimapMark { kind, block_key: key.to_owned(), y, source });
}

fn line_range(doc: &MdDoc, line: usize) -> Range<usize> {
    let end_of_source = doc.source.len();
    let start = (doc.line_starts.get(line).copied().unwrap_or(end_of_source as u32) as usize).min(end_of_source);
    let end = (doc.line_starts.get(line + 1).copied().unwrap_or(end_of_source as u32) as usize).min(end_of_source);
    start..end.max(start)
}

fn kind_rank(kind: MinimapKind) -> u8 {
    match kind {
        MinimapKind::Heading(_) => 0,
        MinimapKind::Task => 1,
        MinimapKind::Table => 2,
        MinimapKind::Code => 3,
        MinimapKind::Find => 4,
    }
}

/// The index of the tick nearest `y`, for click/drag scrubbing.
///
/// `y` is in the same units as [`MinimapMark::y`] (the caller converts strip
/// pixels to content units first). `strip_height` bounds the pointer; the
/// bound is widened to the furthest tick so a strip shorter than a tall
/// document can still reach its last tick. A pointer farther than
/// [`HIT_TOLERANCE`] from every tick, or outside the strip, hits nothing.
/// Ties go to the earlier tick.
pub fn hit_test(marks: &[MinimapMark], y: f32, strip_height: f32) -> Option<usize> {
    if marks.is_empty() || !y.is_finite() || y < 0.0 {
        return None;
    }
    let base = if strip_height.is_finite() { strip_height.max(0.0) } else { 0.0 };
    let extent = marks.iter().filter_map(|mark| mark.y.is_finite().then_some(mark.y)).fold(base, f32::max);
    if y > extent {
        return None;
    }

    let mut best: Option<(usize, f32)> = None;
    for (index, mark) in marks.iter().enumerate() {
        if !mark.y.is_finite() {
            continue;
        }
        let distance = (mark.y - y).abs();
        if distance > HIT_TOLERANCE {
            continue;
        }
        match best {
            None => best = Some((index, distance)),
            Some((_, previous)) if distance < previous => best = Some((index, distance)),
            _ => {}
        }
    }
    best.map(|(index, _)| index)
}
