//! Pure table helper tests: sort, transpose, TSV paste and CSV export (OI-211).

use crate::table_tools::{from_tsv, sort_rows, to_csv, transpose};

/// Builds `Vec<Vec<String>>` from literal cell text.
fn rows(values: &[&[&str]]) -> Vec<Vec<String>> {
    values.iter().map(|row| row.iter().map(|cell| (*cell).to_owned()).collect()).collect()
}

/// A small CSV reader, used only to assert that [`to_csv`] output is lossless
/// (including quoted commas, quotes, LF and CR). It is not production code.
fn parse_csv(input: &str) -> Vec<Vec<String>> {
    let mut all = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            match ch {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(ch),
            }
        } else {
            match ch {
                '"' => quoted = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    all.push(std::mem::take(&mut row));
                }
                _ => field.push(ch),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        all.push(row);
    }
    all
}

#[test]
fn sort_rows_orders_numbers_numerically() {
    let table = rows(&[&["ten", "10"], &["two", "2"], &["one", "1"]]);
    assert_eq!(sort_rows(&table, 1, false), vec![2, 1, 0], "10 follows 2 follows 1");
    assert_eq!(sort_rows(&table, 1, true), vec![0, 1, 2]);
    assert_eq!(sort_rows(&table, 0, false), vec![2, 0, 1], "text column: one, ten, two");
}

#[test]
fn sort_rows_is_case_insensitive_and_uses_no_collation() {
    let table = rows(&[&["b"], &["A"], &["a"], &["B"], &["ä"], &["Z"]]);
    assert_eq!(
        sort_rows(&table, 0, false),
        vec![1, 2, 0, 3, 5, 4],
        "a/A then b/B then Z then ä; ties keep input order"
    );
    let spaces = rows(&[&[" b"], &["a"]]);
    assert_eq!(sort_rows(&spaces, 0, false), vec![0, 1], "cells compare verbatim, no trimming");
}

#[test]
fn sort_rows_is_stable_for_ties_in_both_directions() {
    let table = rows(&[&["x", "1"], &["y", "1.0"], &["z", "1"], &["w", "1"]]);
    assert_eq!(sort_rows(&table, 1, false), vec![0, 1, 2, 3], "1 and 1.0 are equal numbers");
    assert_eq!(sort_rows(&table, 1, true), vec![0, 1, 2, 3]);
}

#[test]
fn sort_rows_falls_back_to_text_when_either_value_is_not_a_number() {
    let table = rows(&[&["2"], &["10x"], &["1"]]);
    assert_eq!(sort_rows(&table, 0, false), vec![2, 1, 0], "text compare: 1, 10x, 2");
    assert_eq!(sort_rows(&table, 0, true), vec![0, 1, 2]);
}

#[test]
fn sort_rows_out_of_range_and_empty_are_identity() {
    let table = rows(&[&["b"], &["a"], &["c"]]);
    assert_eq!(sort_rows(&table, 1, false), vec![0, 1, 2]);
    assert_eq!(sort_rows(&table, 99, true), vec![0, 1, 2]);
    assert!(sort_rows(&[], 0, false).is_empty());

    let ragged = rows(&[&["a", "2"], &["b"], &["c", "1"]]);
    assert_eq!(sort_rows(&ragged, 1, false), vec![1, 2, 0], "missing cell reads as empty text");
}

#[test]
fn transpose_rectangular_and_ragged() {
    assert_eq!(transpose(&rows(&[&["a", "b", "c"], &["d", "e", "f"]])), rows(&[&["a", "d"], &["b", "e"], &["c", "f"]]));
    assert_eq!(
        transpose(&rows(&[&["a", "b"], &["c"], &[]])),
        rows(&[&["a", "c", ""], &["b", "", ""]]),
        "short rows pad with empty strings on the right"
    );
}

#[test]
fn transpose_empty_input() {
    assert!(transpose(&[]).is_empty());
    assert!(transpose(&rows(&[&[], &[]])).is_empty());
}

#[test]
fn from_tsv_splits_tabs_and_crlf_and_keeps_empty_cells() {
    assert_eq!(from_tsv("a\t\tb\r\nc\td\r\n"), rows(&[&["a", "", "b"], &["c", "d"]]));
    assert_eq!(from_tsv("x\ty\nz\tw"), rows(&[&["x", "y"], &["z", "w"]]));
}

#[test]
fn from_tsv_trims_exactly_one_trailing_empty_row() {
    assert_eq!(from_tsv("a\tb\n"), rows(&[&["a", "b"]]));
    assert_eq!(from_tsv("a\tb\n\n"), rows(&[&["a", "b"], &[""]]));
    assert_eq!(
        from_tsv("a\t\n\t\n"),
        rows(&[&["a", ""], &["", ""]]),
        "only the final blank row goes; earlier empty cells and rows stay"
    );
}

#[test]
fn from_tsv_empty_input() {
    assert!(from_tsv("").is_empty());
    assert_eq!(from_tsv("\n"), rows(&[&[""]]), "one trailing empty row is trimmed");
}

#[test]
fn to_csv_quotes_only_fields_with_special_characters() {
    let table = rows(&[&["plain", "a,b", "say \"hi\"", ""], &["line\nbreak", "cr\rhere", "x", "y"]]);
    assert_eq!(to_csv(&table), "plain,\"a,b\",\"say \"\"hi\"\"\",\n\"line\nbreak\",\"cr\rhere\",x,y");
}

#[test]
fn to_csv_round_trips_quoted_fields() {
    let table = rows(&[&["plain", "a,b", "say \"hi\"", ""], &["line\nbreak", "cr\rhere", "x", "y"], &["single"]]);
    assert_eq!(parse_csv(&to_csv(&table)), table);
}

#[test]
fn to_csv_empty_input() {
    assert_eq!(to_csv(&[]), "");
    assert_eq!(to_csv(&rows(&[&["a"]])), "a");
}
