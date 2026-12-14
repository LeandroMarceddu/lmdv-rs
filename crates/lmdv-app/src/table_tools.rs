//! Pure table manipulation helpers for the table action bar (OI-211).
//!
//! These are the data transformations the existing bar/preview needs — sort a
//! column, flip a table, paste spreadsheet text and export CSV. They are
//! deliberately free of I/O, window state, rendering and i18n: the orchestrator
//! owns the UI wiring and the export jobs that call them. Inputs are the drawn
//! cells as plain `String`s; nothing here re-reads a document.
//!
//! Sort and text splits are intentionally simple and locale-free (no Unicode
//! collation, no locale decimal marks), so the result is the same on every
//! machine (ADR: deterministic, offline behavior).

use std::cmp::Ordering;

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
