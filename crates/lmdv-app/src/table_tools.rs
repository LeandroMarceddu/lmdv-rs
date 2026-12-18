//! Pure table manipulation helpers for the table action bar (OI-211) and the
//! table grid's structural editing (OI-250).
//!
//! These are the data transformations the existing bar/preview needs — sort a
//! column, flip a table, paste spreadsheet text and export CSV — plus the
//! row/column insert/delete/move and column-alignment operations the grid
//! toolbar runs. They are deliberately free of I/O, window state, rendering
//! and i18n: the orchestrator owns the UI wiring and the export jobs that call
//! them. Inputs are the raw cells as plain `String`s; nothing here re-reads a
//! document.
//!
//! Sort and text splits are intentionally simple and locale-free (no Unicode
//! collation, no locale decimal marks), so the result is the same on every
//! machine (ADR: deterministic, offline behavior).
//!
//! Table shape rules shared by every operation:
//!
//! * A GFM table keeps row `0` as the header row; body rows are `1..`.
//! * Every row is normalized to the same width (the widest input row, padded
//!   with empty cells on the right) before a structural edit; operations
//!   preserve that width across all rows and the alignment vector.
//! * A table never shrinks below one row and one column: deleting the last row
//!   or last column is rejected (`None`), as is an out-of-range index or an
//!   empty table.
//! * Header operations: deleting row `0` promotes the first body row to the
//!   header (`None` when it is the only row); inserting a row at index `0`
//!   inserts a new blank header and the old header becomes the first body row;
//!   row moves never move the header or exchange a body row with it (row `0`
//!   cannot move down, row `1` cannot move up).

use std::cmp::Ordering;

use lmdv_md::Align;

/// The number of columns in `rows`: the widest row, or zero with no rows.
pub fn column_count(rows: &[Vec<String>]) -> usize {
    rows.iter().map(Vec::len).max().unwrap_or(0)
}

/// Normalizes every row to exactly `columns` cells, padding short rows with
/// empty strings on the right and dropping cells past `columns`.
pub fn normalize_rows(rows: &[Vec<String>], columns: usize) -> Vec<Vec<String>> {
    rows.iter()
        .map(|row| {
            let mut out = row.clone();
            out.resize(columns, String::new());
            out.truncate(columns);
            out
        })
        .collect()
}

fn normalize_align(align: &[Align], columns: usize) -> Vec<Align> {
    let mut out = align.to_vec();
    out.resize(columns, Align::None);
    out.truncate(columns);
    out
}

/// Inserts a blank row at `at` (0..=rows.len()) into a non-empty table with at
/// least one column. Every row keeps the table's widest width.
///
/// `at == 0` inserts a new blank GFM header row; the old header becomes the
/// first body row. `at == rows.len()` appends a blank body row.
pub fn insert_row(rows: &[Vec<String>], at: usize) -> Option<Vec<Vec<String>>> {
    let columns = column_count(rows);
    if rows.is_empty() || columns == 0 || at > rows.len() {
        return None;
    }
    let mut out = normalize_rows(rows, columns);
    out.insert(at, vec![String::new(); columns]);
    Some(out)
}

/// Deletes row `at`, rejecting the table's last remaining row and an
/// out-of-range index. Deleting `at == 0` removes the header and promotes the
/// first body row to the header.
pub fn delete_row(rows: &[Vec<String>], at: usize) -> Option<Vec<Vec<String>>> {
    let columns = column_count(rows);
    if rows.len() <= 1 || columns == 0 || at >= rows.len() {
        return None;
    }
    let mut out = normalize_rows(rows, columns);
    out.remove(at);
    Some(out)
}

/// Moves body row `row` one row up, rejecting the header (`0`) and the first
/// body row (`1`, which cannot take the header's place) so the header stays
/// first.
pub fn move_row_up(rows: &[Vec<String>], row: usize) -> Option<Vec<Vec<String>>> {
    let columns = column_count(rows);
    if columns == 0 || row <= 1 || row >= rows.len() {
        return None;
    }
    let mut out = normalize_rows(rows, columns);
    out.swap(row, row - 1);
    Some(out)
}

/// Moves body row `row` one row down, keeping the header (`0`) fixed and
/// rejecting the last row.
pub fn move_row_down(rows: &[Vec<String>], row: usize) -> Option<Vec<Vec<String>>> {
    let columns = column_count(rows);
    if columns == 0 || row == 0 || row + 1 >= rows.len() {
        return None;
    }
    let mut out = normalize_rows(rows, columns);
    out.swap(row, row + 1);
    Some(out)
}

/// Inserts a blank column at `at` (0..=columns) and a matching
/// [`Align::None`] alignment entry. The alignment vector is normalized to the
/// table's column count first.
pub fn insert_column(rows: &[Vec<String>], align: &[Align], at: usize) -> Option<(Vec<Vec<String>>, Vec<Align>)> {
    let columns = column_count(rows);
    if rows.is_empty() || columns == 0 || at > columns {
        return None;
    }
    let mut out_rows = normalize_rows(rows, columns);
    for row in &mut out_rows {
        row.insert(at, String::new());
    }
    let mut out_align = normalize_align(align, columns);
    out_align.insert(at, Align::None);
    Some((out_rows, out_align))
}

/// Deletes column `column` and its alignment entry, rejecting the table's last
/// remaining column and an out-of-range index.
pub fn delete_column(rows: &[Vec<String>], align: &[Align], column: usize) -> Option<(Vec<Vec<String>>, Vec<Align>)> {
    let columns = column_count(rows);
    if rows.is_empty() || columns <= 1 || column >= columns {
        return None;
    }
    let mut out_rows = normalize_rows(rows, columns);
    for row in &mut out_rows {
        row.remove(column);
    }
    let mut out_align = normalize_align(align, columns);
    out_align.remove(column);
    Some((out_rows, out_align))
}

/// Moves column `column` one place left together with its alignment entry,
/// rejecting column `0` and out-of-range indices.
pub fn move_column_left(
    rows: &[Vec<String>],
    align: &[Align],
    column: usize,
) -> Option<(Vec<Vec<String>>, Vec<Align>)> {
    let columns = column_count(rows);
    if rows.is_empty() || columns == 0 || column == 0 || column >= columns {
        return None;
    }
    let mut out_rows = normalize_rows(rows, columns);
    for row in &mut out_rows {
        row.swap(column, column - 1);
    }
    let mut out_align = normalize_align(align, columns);
    out_align.swap(column, column - 1);
    Some((out_rows, out_align))
}

/// Moves column `column` one place right together with its alignment entry,
/// rejecting the last column and out-of-range indices.
pub fn move_column_right(
    rows: &[Vec<String>],
    align: &[Align],
    column: usize,
) -> Option<(Vec<Vec<String>>, Vec<Align>)> {
    let columns = column_count(rows);
    if rows.is_empty() || columns == 0 || column + 1 >= columns {
        return None;
    }
    let mut out_rows = normalize_rows(rows, columns);
    for row in &mut out_rows {
        row.swap(column, column + 1);
    }
    let mut out_align = normalize_align(align, columns);
    out_align.swap(column, column + 1);
    Some((out_rows, out_align))
}

/// Sets column `column`'s alignment to `alignment`, returning `true` only when
/// the column exists and the alignment changed.
pub fn set_column_align(align: &mut [Align], column: usize, alignment: Align) -> bool {
    let Some(slot) = align.get_mut(column) else { return false };
    if *slot == alignment {
        return false;
    }
    *slot = alignment;
    true
}

/// The canonical GFM delimiter cell for `align` (`:---`, `:---:`, `---:`, or
/// `---`). It matches the table tools' `markdown_table` serializer.
pub fn align_marker(align: Align) -> &'static str {
    match align {
        Align::Left => ":---",
        Align::Center => ":---:",
        Align::Right => "---:",
        Align::None => "---",
    }
}

/// The GFM delimiter row for `align` (without indentation or line ending), or
/// an empty string when there are no columns.
pub fn delimiter_row(align: &[Align]) -> String {
    if align.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    out.push('|');
    for &alignment in align {
        out.push(' ');
        out.push_str(align_marker(alignment));
        out.push_str(" |");
    }
    out
}

/// A stable permutation of the input row indices ordered by `column`.
///
/// Out-of-range columns (including an empty `rows`) return the identity
/// permutation. A cell past a short row's end reads as the empty string.
///
/// Two cells are compared **numerically only when both parse as `f64`** via
/// [`str::parse`] — no trimming, thousands separators, currency or percent
/// signs. Otherwise they are compared case-insensitively with Rust's
/// [`str::to_lowercase`] and plain byte/character order: no Unicode collation,
/// no accent folding. `NaN` compares equal to everything.
///
/// The sort is stable: rows comparing equal keep their original relative order,
/// in both directions. `descending` reverses every non-equal comparison.
pub fn sort_rows(rows: &[Vec<String>], column: usize, descending: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    let widest = rows.iter().map(Vec::len).max().unwrap_or(0);
    if column >= widest {
        return order;
    }
    order.sort_by(|&a, &b| {
        let left = rows[a].get(column).map_or("", String::as_str);
        let right = rows[b].get(column).map_or("", String::as_str);
        let cmp = compare_cells(left, right);
        if descending { cmp.reverse() } else { cmp }
    });
    order
}

/// The value comparison behind [`sort_rows`].
fn compare_cells(left: &str, right: &str) -> Ordering {
    match (left.parse::<f64>(), right.parse::<f64>()) {
        (Ok(a), Ok(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
        _ => left.to_lowercase().cmp(&right.to_lowercase()),
    }
}

/// Flips rows and columns, padding short rows with empty strings on the right.
///
/// The result has one row per input column (the widest row decides how many)
/// and one cell per input row. Empty input, or rows that are all empty, give an
/// empty table.
pub fn transpose(rows: &[Vec<String>]) -> Vec<Vec<String>> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    (0..columns).map(|column| rows.iter().map(|row| row.get(column).cloned().unwrap_or_default()).collect()).collect()
}

/// Splits pasted spreadsheet text on tabs and LF or CRLF line endings.
///
/// Empty cells are preserved. A single trailing empty row (the artifact of a
/// final line break, or of a blank row whose cells are all empty) is removed;
/// earlier blank rows and empty cells stay. A lone `\r` inside a line is kept
/// as cell text — only the `\r` directly before an `\n` is treated as part of
/// the line ending.
pub fn from_tsv(text: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = text
        .split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            line.split('\t').map(str::to_owned).collect()
        })
        .collect();
    if rows.last().is_some_and(|row| row.iter().all(String::is_empty)) {
        rows.pop();
    }
    rows
}

/// Serializes rows as TSV: tabs between cells, LF between rows.
///
/// Cell text is written verbatim (the grid's cells cannot contain tabs or
/// line breaks); empty input gives an empty string.
pub fn to_tsv(rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        for (cell_index, cell) in row.iter().enumerate() {
            if cell_index > 0 {
                out.push('\t');
            }
            out.push_str(&cell.replace(['\t', '\n', '\r'], " "));
        }
    }
    out
}

/// Serializes rows as CSV: commas between cells, LF between rows.
///
/// A field containing a comma, double quote, LF or CR is wrapped in double
/// quotes and its inner quotes are doubled. Other fields are written verbatim;
/// no padding, quoting for spaces, or trailing newline. Empty input gives an
/// empty string.
pub fn to_csv(rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        for (cell_index, cell) in row.iter().enumerate() {
            if cell_index > 0 {
                out.push(',');
            }
            if cell.contains([',', '"', '\n', '\r']) {
                out.push('"');
                for ch in cell.chars() {
                    if ch == '"' {
                        out.push('"');
                    }
                    out.push(ch);
                }
                out.push('"');
            } else {
                out.push_str(cell);
            }
        }
    }
    out
}
