//! Pure table helper tests: sort, transpose, TSV paste, CSV export and
//! structural/alignment operations (OI-211, OI-250).

use lmdv_md::Align;

use crate::table_tools::{
    align_marker, column_count, delete_column, delete_row, delimiter_row, from_tsv, insert_column, insert_row,
    move_column_left, move_column_right, move_row_down, move_row_up, normalize_rows, set_column_align, sort_rows,
    to_csv, transpose,
};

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

// ---- structural row/column operations (OI-250) ---------------------------

#[test]
fn normalize_and_column_count_measure_the_widest_row() {
    let ragged = rows(&[&["a", "b", "c"], &["d"], &[]]);
    assert_eq!(column_count(&ragged), 3);
    assert_eq!(column_count(&[]), 0);
    assert_eq!(
        normalize_rows(&ragged, 3),
        rows(&[&["a", "b", "c"], &["d", "", ""], &["", "", ""]]),
        "short rows pad with empty cells on the right"
    );
    assert_eq!(
        normalize_rows(&ragged, 2),
        rows(&[&["a", "b"], &["d", ""], &["", ""]]),
        "cells past the target width are dropped"
    );
}

#[test]
fn inserting_rows_normalizes_width_and_above_header_is_a_new_header() {
    let ragged = rows(&[&["Name", "Role"], &["Alpha"], &["Beta", "Guest", "extra"]]);
    let above = insert_row(&ragged, 0).expect("inserting above the header is valid");
    assert_eq!(
        above,
        rows(&[&["", "", ""], &["Name", "Role", ""], &["Alpha", "", ""], &["Beta", "Guest", "extra"],]),
        "row 0 is the new blank GFM header and every row shares the widest width"
    );
    let below = insert_row(&ragged, 1).expect("inserting a body row is valid");
    assert_eq!(below[1], vec!["", "", ""]);
    assert_eq!(below[2], vec!["Alpha", "", ""], "the old row moves down");
    let appended = insert_row(&ragged, ragged.len()).expect("appending after the last row is valid");
    assert_eq!(appended.last().map(Vec::len), Some(3), "appended row matches table width");

    assert!(insert_row(&[], 0).is_none(), "no rows means no table shape");
    assert!(insert_row(&rows(&[&[], &[]]), 0).is_none(), "zero columns is rejected");
    assert!(insert_row(&ragged, ragged.len() + 1).is_none(), "past the end is rejected");
}

#[test]
fn deleting_rows_promotes_the_first_body_row_and_rejects_the_last_row() {
    let table = rows(&[&["Name", "Role"], &["Alpha", "Owner"], &["Beta", "Guest"]]);
    let deleted_header = delete_row(&table, 0).expect("deleting a header with body rows is valid");
    assert_eq!(
        deleted_header,
        rows(&[&["Alpha", "Owner"], &["Beta", "Guest"]]),
        "the first body row is promoted to the header"
    );
    let deleted_body = delete_row(&table, 1).expect("deleting a body row is valid");
    assert_eq!(deleted_body, rows(&[&["Name", "Role"], &["Beta", "Guest"]]));

    let one_row = rows(&[&["Name", "Role"]]);
    assert!(delete_row(&one_row, 0).is_none(), "the last remaining row cannot be deleted");
    assert!(delete_row(&table, 3).is_none(), "out-of-range row is rejected");
    assert!(delete_row(&[], 0).is_none(), "empty table is rejected");
    assert!(delete_row(&rows(&[&[], &[]]), 0).is_none(), "zero-column shape is rejected");

    let ragged = rows(&[&["H"], &["a", "b"], &[]]);
    assert_eq!(
        delete_row(&ragged, 0).expect("ragged rows normalize first"),
        rows(&[&["a", "b"], &["", ""]]),
        "deletion normalizes every surviving row to the widest width"
    );
}

#[test]
fn moving_rows_keeps_the_header_first_and_swaps_only_body_rows() {
    let table = rows(&[&["Name"], &["Alpha", "1"], &["Beta"], &["Gamma", "3", "x"]]);
    assert_eq!(
        move_row_up(&table, 2).expect("second body row moves up"),
        rows(&[&["Name", "", ""], &["Beta", "", ""], &["Alpha", "1", ""], &["Gamma", "3", "x"]]),
        "the header stays at row 0 and rows are width-normalized"
    );
    assert_eq!(
        move_row_down(&table, 1).expect("first body row moves down"),
        rows(&[&["Name", "", ""], &["Beta", "", ""], &["Alpha", "1", ""], &["Gamma", "3", "x"]])
    );

    assert!(move_row_up(&table, 0).is_none(), "the header never moves up");
    assert!(move_row_up(&table, 1).is_none(), "the first body row never trades places with the header");
    assert!(move_row_up(&table, 4).is_none(), "an out-of-range row is rejected");
    assert!(move_row_down(&table, 0).is_none(), "the header never moves down into the body");
    assert!(move_row_down(&table, 3).is_none(), "the last body row cannot move down");
    assert!(move_row_up(&rows(&[&["only"]]), 0).is_none());
    assert_eq!(
        move_row_up(&table, 3).expect("the last body row can move up"),
        rows(&[&["Name", "", ""], &["Alpha", "1", ""], &["Gamma", "3", "x"], &["Beta", "", ""]])
    );
}

#[test]
fn column_operations_keep_rows_and_alignments_in_step_and_reject_the_last_column() {
    let table = rows(&[&["Name", "Role", "Notes"], &["Alpha", "Owner"], &["Beta", "Guest", "plain"]]);
    let align = [Align::Left, Align::Center, Align::Right];

    let (inserted_rows, inserted_align) = insert_column(&table, &align, 1).expect("inserting a column is valid");
    assert_eq!(
        inserted_rows,
        rows(&[&["Name", "", "Role", "Notes"], &["Alpha", "", "Owner", ""], &["Beta", "", "Guest", "plain"],]),
        "every row gains a blank cell at the insertion index"
    );
    assert_eq!(inserted_align, [Align::Left, Align::None, Align::Center, Align::Right]);
    assert!(inserted_rows.iter().all(|row| row.len() == inserted_align.len()));

    let (appended_rows, appended_align) = insert_column(&table, &align, 3).expect("appending a column is valid");
    assert!(appended_rows.iter().all(|row| row.len() == 4));
    assert_eq!(appended_align.last(), Some(&Align::None));
    assert!(insert_column(&table, &align, 4).is_none(), "past the last column is rejected");
    assert!(insert_column(&[], &align, 0).is_none());
    assert!(insert_column(&rows(&[&[]]), &[], 0).is_none(), "zero-column shape is rejected");

    let (deleted_rows, deleted_align) = delete_column(&table, &align, 1).expect("deleting a middle column is valid");
    assert_eq!(deleted_rows, rows(&[&["Name", "Notes"], &["Alpha", ""], &["Beta", "plain"]]));
    assert_eq!(deleted_align, [Align::Left, Align::Right]);
    assert!(delete_column(&rows(&[&["Only"]]), &[Align::Center], 0).is_none(), "last column rejected");
    assert!(delete_column(&table, &align, 3).is_none(), "out-of-range column rejected");

    let (left_rows, left_align) = move_column_left(&table, &align, 2).expect("moving a later column left is valid");
    assert_eq!(left_rows, rows(&[&["Name", "Notes", "Role"], &["Alpha", "", "Owner"], &["Beta", "plain", "Guest"]]));
    assert_eq!(left_align, [Align::Left, Align::Right, Align::Center]);

    let (right_rows, right_align) =
        move_column_right(&table, &align, 0).expect("moving an earlier column right is valid");
    assert_eq!(right_rows, rows(&[&["Role", "Name", "Notes"], &["Owner", "Alpha", ""], &["Guest", "Beta", "plain"]]));
    assert_eq!(right_align, [Align::Center, Align::Left, Align::Right]);
    assert!(move_column_left(&table, &align, 0).is_none());
    assert!(move_column_left(&table, &align, 3).is_none());
    assert!(move_column_right(&table, &align, 2).is_none(), "the last column cannot move right");
    assert!(move_column_right(&table, &align, 3).is_none());
}

#[test]
fn column_alignment_helpers_set_values_and_generate_the_gfm_delimiter_row() {
    let mut align = vec![Align::None, Align::Left];
    assert!(set_column_align(&mut align, 1, Align::Center));
    assert_eq!(align, [Align::None, Align::Center]);
    assert!(!set_column_align(&mut align, 1, Align::Center), "setting the same value is not a change");
    assert!(!set_column_align(&mut align, 2, Align::Right), "out-of-range column is rejected");
    assert!(set_column_align(&mut align, 0, Align::Right));
    assert_eq!(align, [Align::Right, Align::Center]);

    assert_eq!(align_marker(Align::None), "---");
    assert_eq!(align_marker(Align::Left), ":---");
    assert_eq!(align_marker(Align::Center), ":---:");
    assert_eq!(align_marker(Align::Right), "---:");
    assert_eq!(
        delimiter_row(&[Align::Left, Align::Center, Align::Right, Align::None]),
        "| :--- | :---: | ---: | --- |"
    );
    assert_eq!(delimiter_row(&[]), "", "no columns means no delimiter row");
}
