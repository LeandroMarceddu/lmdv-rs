//! Unit tests for the pure document-structure minimap model (OI-203).

use std::sync::Arc;

use lmdv_md::{Block, BlockSpan, Inline, InlineObject, InlineObjectKind, MdDoc, SourceMap, Table};

use crate::minimap::{HIT_TOLERANCE, MinimapKind, MinimapMark, hit_test, marks};

fn mark(kind: MinimapKind, y: f32) -> MinimapMark {
    MinimapMark { kind, block_key: "b0".to_owned(), y, source: 0..1 }
}

/// One parsed task checkbox whose object maps to a known source byte.
fn task_at(source: usize) -> Inline {
    let mut map = SourceMap::new();
    map.push(0..3, source);
    Inline {
        text: "\u{fffc}".to_owned(),
        objects: vec![InlineObject {
            range: 0..3,
            kind: InlineObjectKind::TaskCheckbox { checked: false },
            html: None,
        }],
        source_map: map,
        ..Inline::default()
    }
}

/// A hand-built tree: a list holding a task and a table, then a quoted task,
/// followed by a code block whose text contains a literal `- [ ]` that must
/// not become a tick. Twelve `aaaa\n` lines plus the trailing empty line.
fn nested_doc() -> MdDoc {
    let source = "aaaa\n".repeat(12);
    let line_starts: Vec<u32> = std::iter::once(0)
        .chain(source.bytes().enumerate().filter_map(|(index, byte)| (byte == b'\n').then_some((index + 1) as u32)))
        .collect();
    MdDoc {
        source: Arc::from(source),
        block_spans: vec![
            BlockSpan { key: "b0".to_owned(), source: 5..25, line: 1, end_line: 5 },
            BlockSpan { key: "b1".to_owned(), source: 30..40, line: 6, end_line: 8 },
        ],
        blocks: vec![
            Block::List {
                ordered: false,
                start: 1,
                tight: true,
                items: vec![
                    vec![
                        Block::Para(task_at(5)),
                        Block::Table(Table {
                            align: Vec::new(),
                            head: Vec::new(),
                            rows: Vec::new(),
                            source: 15..25,
                            line: 3,
                        }),
                    ],
                    vec![Block::Quote { blocks: vec![Block::Para(task_at(45))], callout: None }],
                ],
            },
            Block::Code { lang: None, text: "- [ ] not a task".to_owned(), source: 30..40 },
        ],
        line_starts: Arc::from(line_starts),
        ..MdDoc::default()
    }
}

const MIXED: &str = concat!(
    "# A\n\n",
    "para\n\n",
    "- [ ] task\n\n",
    "| a | b |\n| --- | --- |\n| 1 | 2 |\n\n",
    "```rust\nlet x = 1;\n```\n\n",
    "## B\n\n",
    "- [x] done\n",
);

#[test]
fn nested_headings_keep_their_level_and_top_level_block_key() {
    let doc = lmdv_md::parse("# Top\n\n## Section\n\n### Deep\n\n> #### Quoted\n>\n> Text\n");
    let result = marks(&doc, 800.0);
    assert_eq!(result.len(), 4, "{result:?}");
    let expected: [(MinimapKind, &str); 4] = [
        (MinimapKind::Heading(1), "b0"),
        (MinimapKind::Heading(2), "b1"),
        (MinimapKind::Heading(3), "b2"),
        (MinimapKind::Heading(4), "b3"),
    ];
    for (mark, (kind, key)) in result.iter().zip(expected) {
        assert_eq!(mark.kind, kind);
        assert_eq!(mark.block_key, key, "a heading in a quote belongs to the quote's top-level block");
    }
    // Lines 0, 2, 4 and 6 of ten, over 800 points.
    for (mark, expected_y) in result.iter().zip([0.0, 160.0, 320.0, 480.0]) {
        assert!((mark.y - expected_y).abs() < 0.01, "{:?} at {} vs {expected_y}", mark.kind, mark.y);
    }
}

#[test]
fn tasks_tables_and_fences_in_nested_blocks_get_ticks() {
    let result = marks(&nested_doc(), 260.0);
    assert_eq!(result.len(), 4, "{result:?}");
    assert_eq!(result[0].kind, MinimapKind::Task);
    assert_eq!(result[0].block_key, "b0");
    assert_eq!(result[0].source, 5..8);
    assert_eq!(result[1].kind, MinimapKind::Table);
    assert_eq!(result[1].block_key, "b0");
    assert_eq!(result[1].source, 15..25);
    assert_eq!(result[2].kind, MinimapKind::Code);
    assert_eq!(result[2].block_key, "b1");
    assert_eq!(result[2].source, 30..40);
    assert_eq!(result[3].kind, MinimapKind::Task);
    assert_eq!(result[3].block_key, "b0", "the quoted task inherits the list's top-level key");
    assert_eq!(result[3].source, 45..48);
    assert_eq!(
        result.iter().filter(|mark| mark.kind == MinimapKind::Task).count(),
        2,
        "the literal checkbox inside the fence is not a task"
    );
    assert!(result.iter().all(|mark| mark.kind != MinimapKind::Find), "find marks are added by the caller");
}

#[test]
fn a_task_inside_a_table_cell_is_its_own_tick() {
    let doc = MdDoc {
        source: Arc::from("aaaa\n".repeat(8)),
        block_spans: vec![BlockSpan { key: "b0".to_owned(), source: 0..30, line: 0, end_line: 6 }],
        blocks: vec![Block::Table(Table {
            align: Vec::new(),
            head: vec![task_at(6)],
            rows: vec![vec![task_at(12)]],
            source: 0..30,
            line: 0,
        })],
        line_starts: Arc::from(vec![0, 5, 10, 15, 20, 25, 30, 35, 40]),
        ..MdDoc::default()
    };
    let result = marks(&doc, 80.0);
    assert_eq!(result.len(), 3, "{result:?}");
    assert_eq!(result[0].kind, MinimapKind::Table);
    assert_eq!(result[1].kind, MinimapKind::Task);
    assert_eq!(result[1].source, 6..9);
    assert_eq!(result[2].kind, MinimapKind::Task);
    assert_eq!(result[2].source, 12..15);
    assert!(result.iter().all(|mark| mark.block_key == "b0"));
}

#[test]
fn an_empty_document_has_no_ticks() {
    for source in ["", "\n\n"] {
        let doc = lmdv_md::parse(source);
        assert!(doc.blocks.is_empty() && doc.headings.is_empty(), "fixture {source:?}");
        assert!(marks(&doc, 800.0).is_empty(), "fixture {source:?}");
    }
}

#[test]
fn ticks_are_monotonic_and_stay_inside_the_content_height() {
    let result = marks(&lmdv_md::parse(MIXED), 400.0);
    assert_eq!(result.len(), 6, "{result:?}");
    let ys: Vec<f32> = result.iter().map(|mark| mark.y).collect();
    assert!(ys.windows(2).all(|pair| pair[0] <= pair[1]), "{ys:?}");
    assert!(ys.iter().all(|y| (0.0..=400.0).contains(y)), "{ys:?}");
    assert_eq!(result[0].kind, MinimapKind::Heading(1));
    assert_eq!(result.iter().filter(|mark| mark.kind == MinimapKind::Task).count(), 2);
    assert!(result.iter().any(|mark| mark.kind == MinimapKind::Table));
    assert!(result.iter().any(|mark| mark.kind == MinimapKind::Code));

    let flat = marks(&lmdv_md::parse(MIXED), 0.0);
    assert!(!flat.is_empty());
    assert!(flat.iter().all(|mark| mark.y == 0.0));
}

#[test]
fn hit_test_takes_the_nearest_tick_within_the_tolerance() {
    let result =
        vec![mark(MinimapKind::Heading(1), 10.0), mark(MinimapKind::Task, 50.0), mark(MinimapKind::Code, 90.0)];
    assert_eq!(hit_test(&result, 12.0, 100.0), Some(0));
    assert_eq!(hit_test(&result, 48.0, 100.0), Some(1));
    assert_eq!(hit_test(&result, 92.0, 100.0), Some(2));
    assert_eq!(hit_test(&result, 10.0 + HIT_TOLERANCE, 100.0), Some(0), "the boundary still hits");
    assert_eq!(hit_test(&result, 10.0 + HIT_TOLERANCE + 0.01, 100.0), None, "just past the tolerance misses");
    assert_eq!(hit_test(&result, 30.0, 100.0), None, "between two far ticks");
    let tied = vec![mark(MinimapKind::Heading(2), 10.0), mark(MinimapKind::Find, 20.0)];
    assert_eq!(hit_test(&tied, 15.0, 100.0), Some(0), "a tie keeps the earlier tick");
}

#[test]
fn hit_test_rejects_out_of_range_and_degenerate_pointers() {
    let result = vec![mark(MinimapKind::Find, 98.0)];
    assert_eq!(hit_test(&result, 99.0, 100.0), Some(0));
    assert_eq!(hit_test(&result, 101.0, 100.0), None, "past the strip edge misses");
    assert_eq!(hit_test(&result, -1.0, 100.0), None);
    assert_eq!(hit_test(&result, f32::NAN, 100.0), None);
    assert_eq!(hit_test(&result, f32::INFINITY, 100.0), None);
    assert_eq!(hit_test(&result, 98.0, 0.0), Some(0), "a zero-height strip still spans its ticks");
    assert_eq!(hit_test(&[], 50.0, 100.0), None);
}
