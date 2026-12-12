//! Tests for the pure line diff (OI-212). No UI, no I/O: only the frozen
//! `diff`/`rows` API is exercised.

use crate::diff_view::{DiffLine, DiffRow, TRUNCATED_MARKER, diff, rows};

fn same(text: &str) -> DiffLine {
    DiffLine::Same(text.to_owned())
}

fn added(text: &str) -> DiffLine {
    DiffLine::Added(text.to_owned())
}

fn removed(text: &str) -> DiffLine {
    DiffLine::Removed(text.to_owned())
}

fn row(left: Option<usize>, right: Option<usize>, left_line: Option<&str>, right_line: Option<&str>) -> DiffRow {
    DiffRow { left, right, left_line: left_line.map(str::to_owned), right_line: right_line.map(str::to_owned) }
}

/// One LF-terminated line per entry, as a document's source would hold.
fn document(lines: &[String]) -> String {
    let mut text = String::new();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    text
}

fn is_marker(line: &DiffLine) -> bool {
    matches!(line, DiffLine::Same(text) if text.as_str() == TRUNCATED_MARKER)
}

#[test]
fn identical_documents_produce_only_same_lines() {
    assert_eq!(diff("a\nb\nc\n", "a\nb\nc\n"), vec![same("a"), same("b"), same("c")]);
    assert_eq!(diff("single", "single"), vec![same("single")]);
    assert_eq!(diff("", ""), Vec::<DiffLine>::new());
}

#[test]
fn rows_of_identical_documents_number_both_sides() {
    assert_eq!(
        rows("a\nb\n", "a\nb\n"),
        vec![row(Some(0), Some(0), Some("a"), Some("a")), row(Some(1), Some(1), Some("b"), Some("b")),]
    );
    assert!(rows("", "").is_empty());
}

#[test]
fn pure_insertion_of_one_line() {
    assert_eq!(diff("a\nc\n", "a\nb\nc\n"), vec![same("a"), added("b"), same("c")]);
    // Insertions at either edge keep every original line unchanged.
    assert_eq!(diff("b\nc\n", "a\nb\nc\n"), vec![added("a"), same("b"), same("c")]);
    assert_eq!(diff("a\nb\n", "a\nb\nc\n"), vec![same("a"), same("b"), added("c")]);
}

#[test]
fn pure_deletion_of_one_line() {
    assert_eq!(diff("a\nb\nc\n", "a\nc\n"), vec![same("a"), removed("b"), same("c")]);
    assert_eq!(diff("a\nb\nc\n", "b\nc\n"), vec![removed("a"), same("b"), same("c")]);
    assert_eq!(diff("a\nb\nc\n", "a\nb\n"), vec![same("a"), same("b"), removed("c")]);
}

#[test]
fn replacement_is_removed_then_added() {
    assert_eq!(diff("a\nb\nc\n", "a\nx\nc\n"), vec![same("a"), removed("b"), added("x"), same("c")]);
}

#[test]
fn replacement_aligns_into_one_row() {
    assert_eq!(
        rows("a\nb\nc\n", "a\nx\nc\n"),
        vec![
            row(Some(0), Some(0), Some("a"), Some("a")),
            row(Some(1), Some(1), Some("b"), Some("x")),
            row(Some(2), Some(2), Some("c"), Some("c")),
        ]
    );
}

#[test]
fn interleaved_changes_stay_in_order() {
    let old = "a\nb\nc\nd\ne\n";
    let new = "a\nB\nc\nD\ne\n";
    assert_eq!(
        diff(old, new),
        vec![same("a"), removed("b"), added("B"), same("c"), removed("d"), added("D"), same("e"),]
    );
    assert_eq!(
        rows(old, new),
        vec![
            row(Some(0), Some(0), Some("a"), Some("a")),
            row(Some(1), Some(1), Some("b"), Some("B")),
            row(Some(2), Some(2), Some("c"), Some("c")),
            row(Some(3), Some(3), Some("d"), Some("D")),
            row(Some(4), Some(4), Some("e"), Some("e")),
        ]
    );
}

#[test]
fn unequal_change_runs_are_padded_with_a_gap() {
    let old = "a\nb\nc\n";
    let new = "a\nx\ny\nc\n";
    assert_eq!(diff(old, new), vec![same("a"), removed("b"), added("x"), added("y"), same("c")]);
    assert_eq!(
        rows(old, new),
        vec![
            row(Some(0), Some(0), Some("a"), Some("a")),
            row(Some(1), Some(1), Some("b"), Some("x")),
            row(None, Some(2), None, Some("y")),
            row(Some(2), Some(3), Some("c"), Some("c")),
        ]
    );
}

#[test]
fn empty_documents_and_empty_sides() {
    assert_eq!(diff("", "a\n"), vec![added("a")]);
    assert_eq!(diff("a\n", ""), vec![removed("a")]);
    assert_eq!(rows("", "a\n"), vec![row(None, Some(0), None, Some("a"))]);
    assert_eq!(rows("a\n", ""), vec![row(Some(0), None, Some("a"), None)]);
}

#[test]
fn crlf_is_normalized_to_lf() {
    assert_eq!(diff("a\r\nb\r\n", "a\nb\n"), vec![same("a"), same("b")]);
    assert_eq!(diff("a\r\nb", "a\r\nb\r\n"), vec![same("a"), same("b")]);
    assert_eq!(diff("\r\n", "\n"), vec![same("")]);
}

#[test]
fn a_lone_carriage_return_inside_a_line_is_kept() {
    assert_eq!(diff("a\rb\n", "a\rb\n"), vec![same("a\rb")]);
    assert_ne!(diff("a\rb\n", "a\nb\n"), vec![same("a"), same("b")]);
}

#[test]
fn a_trailing_newline_does_not_create_a_line() {
    assert_eq!(diff("a\n", "a"), vec![same("a")]);
    assert_eq!(diff("a\n\n", "a\n"), vec![same("a"), removed("")]);
}

#[test]
fn blank_lines_are_kept_when_meaningful() {
    assert_eq!(diff("\n", ""), vec![removed("")]);
    assert_eq!(diff("\n\n", "\n"), vec![removed(""), same("")]);
}

#[test]
fn exactly_at_the_cap_uses_the_full_diff() {
    let before: Vec<String> = (0..2_000).map(|i| format!("line {i}")).collect();
    let mut after = before.clone();
    after[1_000] = "CHANGED".to_owned();
    let lines = diff(&document(&before), &document(&after));

    assert!(!lines.iter().any(is_marker), "the cap is strictly over 2000");
    assert_eq!(lines.iter().filter(|line| matches!(line, DiffLine::Same(_))).count(), 1_999);
    assert_eq!(lines.iter().filter(|line| matches!(line, DiffLine::Removed(_))).count(), 1);
    assert_eq!(lines.iter().filter(|line| matches!(line, DiffLine::Added(_))).count(), 1);
}

#[test]
fn over_the_cap_uses_prefix_suffix_with_a_marker() {
    let before: Vec<String> = (0..2_001).map(|i| format!("line {i}")).collect();
    let mut after = before.clone();
    after[1_000] = "CHANGED".to_owned();
    let lines = diff(&document(&before), &document(&after));

    let marker_at = lines.iter().position(is_marker).expect("one marker line");
    assert_eq!(marker_at, 1_000, "a thousand common lines precede the change");
    assert_eq!(lines.len(), 2_001, "a thousand common lines follow it");
    assert!(!lines.iter().any(|line| matches!(line, DiffLine::Added(_) | DiffLine::Removed(_))));
    assert_eq!(lines[999], same("line 999"));
    assert_eq!(lines[1_001], same("line 1001"));
}

#[test]
fn over_cap_the_marker_is_shown_on_both_sides_in_rows() {
    let before: Vec<String> = (0..2_001).map(|i| format!("line {i}")).collect();
    let mut after = before.clone();
    after[1_000] = "CHANGED".to_owned();
    let table = rows(&document(&before), &document(&after));

    let marked: Vec<&DiffRow> =
        table.iter().filter(|entry| entry.left_line.as_deref() == Some(TRUNCATED_MARKER)).collect();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].right_line.as_deref(), Some(TRUNCATED_MARKER));
    // 1000 prefix rows + the marker row + 1000 suffix rows.
    assert_eq!(table.len(), 2_001);
}

#[test]
fn output_is_deterministic_and_ties_are_broken_the_same_way() {
    let old = "a\nb\nc\nd\n";
    let new = "b\nd\na\nc\n";
    let expected = diff(old, new);
    for _ in 0..8 {
        assert_eq!(diff(old, new), expected);
        assert_eq!(rows(old, new), rows(old, new));
    }
    // Equal LCS paths prefer the addition in the backward pass, so the forward
    // diff shows the removal first. Lock that choice against regressions.
    assert_eq!(diff("a\nb\n", "b\na\n"), vec![removed("a"), same("b"), added("a")]);
}
