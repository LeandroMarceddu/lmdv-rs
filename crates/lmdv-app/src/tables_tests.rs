//! Table action bar, preview, filter/sort/freeze and TSV copy tests (P6-T,
//! M-06, X-16, V-11–V-18).

use lmdv_core::DocumentId;
use lmdv_render::{TableCell, TableRef};
use rune::{ElementInfo, Tx, WheelEvent};
use rune_kit::SortDir;
use tempfile::TempDir;

use crate::tables::{
    SortKey, TABLE_PREVIEW_SCROLL, TablePreview, TableTarget, copy_tsv, fold, highlight_ranges, minimum_widths,
    natural_widths, plan_widths, sort_order,
};
use crate::test_support;
use crate::window::WindowState;

fn window(temp: &TempDir) -> WindowState {
    WindowState::new(test_support::shared(temp))
}

/// A drawn table with plain cells, for the pure tests.
fn drawn_table(head: &[&str], rows: &[&[&str]]) -> TableRef {
    let columns = head.len().max(rows.iter().map(|row| row.len()).max().unwrap_or(0));
    let pad = |cells: &[&str]| {
        cells
            .iter()
            .map(|cell| TableCell::plain(*cell))
            .chain(std::iter::repeat_with(TableCell::default).take(columns))
            .take(columns)
            .collect::<Vec<_>>()
    };
    TableRef {
        block: "b1".to_owned(),
        index: 1,
        source: 0..1,
        line: 0,
        end_line: rows.len() + 2,
        align: vec![lmdv_md::Align::None; columns],
        head: pad(head),
        rows: rows.iter().map(|row| pad(row)).collect(),
        columns,
    }
}

fn target(table: TableRef) -> TableTarget {
    TableTarget { tab: 1u32, doc: DocumentId(1), revision: 0, table }
}

fn preview_of(table: TableRef, width: f32) -> TablePreview {
    TablePreview::new(target(table), width)
}

/// Lays the state out headlessly and returns every element it drew.
fn render(state: WindowState) -> Vec<ElementInfo> {
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    runtime.elements()
}

fn keys(elements: &[ElementInfo]) -> Vec<&str> {
    elements.iter().filter_map(|element| element.key.as_deref()).collect()
}

// ---- the action bar -------------------------------------------------------

#[test]
fn every_table_gets_a_copy_and_preview_bar_and_none_without_a_table() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Notes", "# Notes\n\n| A | B |\n| - | - |\n| 1 | 2 |\n");
    let model = state.active_tab().and_then(|tab| tab.view.reader.clone()).expect("the model");
    let table = lmdv_render::table_refs(&model).into_iter().next().expect("one table");

    let elements = render(state);
    let drawn = keys(&elements);
    let copy = format!("table-copy-{}", table.block);
    let open = format!("table-preview-{}", table.block);
    assert!(drawn.iter().any(|key| *key == copy), "the bar's copy button: {drawn:?}");
    assert!(drawn.iter().any(|key| *key == open), "the bar's preview button");
    let copy = elements.iter().find(|element| element.key.as_deref() == Some(copy.as_str())).expect("copy");
    assert!(copy.focusable, "the bar is reachable by keyboard, not only hover");
    assert_eq!(copy.label.as_deref(), Some("Copy table (for Excel)"));
    let open = elements.iter().find(|element| element.key.as_deref() == Some(open.as_str())).expect("preview");
    assert_eq!(open.label.as_deref(), Some("Open preview"));

    let mut start = window(&temp);
    for id in ["table.copy", "table.preview", "table.filter-reset", "table.sort-reset"] {
        let command = crate::commands::lookup_command(id).expect("command");
        assert!(!(command.enabled)(&start), "{id} is disabled with no table");
    }
    crate::view::scene_start(&mut start);
    let elements = render(start);
    let drawn = keys(&elements);
    assert!(!drawn.iter().any(|key| key.starts_with("table-copy-")), "a page with no table draws no bar");
}

// ---- TSV copy (X-16, V-16) ------------------------------------------------

#[test]
fn the_bar_copies_the_whole_table_as_tsv() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Notes", "# Notes\n\n| Name | Qty |\n| - | - |\n| Alpha | 2 |\n| Beta | 10 |\n");
    let model = state.active_tab().and_then(|tab| tab.view.reader.clone()).expect("the model");
    let table = lmdv_render::table_refs(&model).into_iter().next().expect("one table");
    state.select_table(table.clone());

    let board = rune::clipboard::memory();
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.use_clipboard(&board);
    runtime.update(|state: &mut WindowState, tx: &mut Tx| {
        assert!(state.run_command("table.copy", tx));
    });
    runtime.frame(0.0);

    let copied = board.content().expect("the clipboard");
    assert_eq!(copied.text(), "Name\tQty\nAlpha\t2\nBeta\t10");
    let notice = runtime.state.ui.notice.as_ref().expect("a localized notice");
    assert_eq!(notice.text, "Table copied.");
    let flash = runtime.state.tables.flash.borrow().clone();
    assert_eq!(flash.map(|(block, _)| block).as_deref(), Some(table.block.as_str()), "the bar shows its check");
}

#[test]
fn a_preview_copies_only_its_shown_rows_in_their_shown_order() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);

    // A filter alone: the hidden rows travel as the visibility mask and the
    // header stays (V-16).
    state.reset_table_sort();
    state.set_table_filter("alpha beta");
    let copied = state.table_preview().expect("preview").copy_tsv();
    let lines: Vec<&str> = copied.lines().collect();
    assert_eq!(lines.len(), 3, "header plus the two matching rows: {copied}");
    assert!(lines[0].starts_with("Name\tOwner\tAmount\tUpdated\tNotes\tReference\tSummary\tStatus"));
    assert!(lines[1].starts_with("Alpha one\tAna\t"), "{copied}");
    assert!(lines[2].starts_with("Alpha beta three\tCid\t"), "{copied}");
    assert!(!copied.contains("Beta two"), "a hidden row never reaches the clipboard");

    // A sort reorders the same visible rows; the header still leads.
    state.cycle_table_sort(0);
    let copied = state.table_preview().expect("preview").copy_tsv();
    let lines: Vec<&str> = copied.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[1].starts_with("Alpha beta three\t"), "ascending order: {copied}");
    assert!(lines[2].starts_with("Alpha one\t"), "{copied}");

    // Copying from the preview writes the clipboard through the same command.
    let board = rune::clipboard::memory();
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.use_clipboard(&board);
    runtime.update(|state: &mut WindowState, tx: &mut Tx| {
        assert!(state.run_command("table.copy", tx));
    });
    runtime.frame(0.0);
    assert_eq!(board.content().expect("clipboard").text(), copied);
}

#[test]
fn an_empty_table_has_nothing_to_copy() {
    let table = drawn_table(&["Name"], &[]);
    assert_eq!(copy_tsv(&table, None, &[true]), "Name");
    let empty = drawn_table(&[], &[]);
    assert_eq!(copy_tsv(&empty, None, &[]), "");
    assert_eq!(copy_tsv(&empty, None, &[]), "");
}

// ---- filter (V-13) --------------------------------------------------------

#[test]
fn the_filter_keeps_rows_with_every_word_accent_and_case_folded() {
    let table = drawn_table(
        &["Name"],
        &[&["Café Alpha"], &["BETA alpha"], &["alpha only"], &["beta only"], &["ÁLPHA BÉTA extra"]],
    );
    let mut preview = preview_of(table, 1000.0);
    preview.query.replace_text("ALPHA beta".to_owned());
    preview.apply_filter();
    let shown: Vec<usize> = preview.shown().to_vec();
    assert_eq!(shown, [1, 4], "both words, case and accents folded");
    assert_eq!(preview.count_text(), "2 of 5 rows");
    assert_eq!(preview.empty_text(), None);

    preview.clear_filter();
    assert_eq!(preview.shown().len(), 5);
    assert!(preview.visible.iter().all(|visible| *visible));

    preview.query.replace_text("nothing".to_owned());
    preview.apply_filter();
    assert!(preview.shown().is_empty());
    assert_eq!(preview.empty_text().as_deref(), Some("No row contains “nothing”"));
    assert_eq!(preview.count_text(), "0 of 5 rows");
}

#[test]
fn filter_matches_map_back_to_the_accented_characters() {
    let words = vec!["alpha".chars().collect::<Vec<_>>(), "beta".chars().collect()];
    let text = "ÁLPHA and BÉTA";
    let ranges = highlight_ranges(text, &words);
    assert_eq!(ranges.len(), 2);
    assert_eq!(&text[ranges[0].clone()], "ÁLPHA");
    assert_eq!(&text[ranges[1].clone()], "BÉTA");
    assert_eq!(fold("Café ÁLPHA"), "cafe alpha");
}

#[test]
fn the_filter_applies_after_the_debounce() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    state.clear_table_filter();
    let preview = state.tables.preview.as_mut().expect("preview");
    preview.query.replace_text("gamma".to_owned());
    preview.due = Some(0.9);
    let mut tx = Tx::default();

    assert!(!state.poll_tables(0.5, &mut tx), "the debounce has not elapsed");
    assert_eq!(state.table_preview().expect("preview").shown().len(), 8);
    assert!(state.poll_tables(0.9, &mut tx), "the filter applies");
    let preview = state.table_preview().expect("preview");
    assert_eq!(preview.applied, "gamma");
    assert_eq!(preview.shown().len(), 2, "the word reaches a note as well as a name");
    let names: Vec<&str> = preview.shown().iter().map(|&row| preview.cell(false, row, 0)).collect();
    assert_eq!(names, ["Beta two", "Gamma four"]);
    assert_eq!(preview.due, None);
}

#[test]
fn widths_stay_locked_while_the_filter_changes() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    let before = state.table_preview().expect("preview").widths.clone();
    state.set_table_filter("gamma");
    let after = state.table_preview().expect("preview").widths.clone();
    assert_eq!(before, after, "columns never jump with the filter");
    assert!(state.table_preview().is_some_and(|preview| preview.overflow), "the scene's wide table opens at 100%");
    assert!(state.table_preview().is_some_and(|preview| preview.frozen), "and holds its short first column");
}

// ---- sort (V-15) ----------------------------------------------------------

#[test]
fn a_header_click_cycles_ascending_descending_and_original() {
    let table = drawn_table(&["Qty"], &[&["10"], &["2"], &["100"]]);
    let mut preview = preview_of(table, 1000.0);
    let order = |preview: &TablePreview| preview.shown().to_vec();
    preview.cycle_sort(0);
    assert_eq!(preview.sort.map(|(_, dir)| dir), Some(SortDir::Ascending));
    assert_eq!(order(&preview), [1, 0, 2], "numbers sort by value: 2, 10, 100");
    preview.cycle_sort(0);
    assert_eq!(preview.sort.map(|(_, dir)| dir), Some(SortDir::Descending));
    assert_eq!(order(&preview), [2, 0, 1]);
    preview.cycle_sort(0);
    assert_eq!(preview.sort, None);
    assert_eq!(order(&preview), [0, 1, 2], "the third click restores the document's order");
}

#[test]
fn numeric_columns_strip_currency_units_and_vote_on_the_decimal_mark() {
    let table = drawn_table(&["Price"], &[&["€1.234,50"], &["12,50"], &["−3,00"], &[""]]);
    let order = sort_order(&table, 0, SortDir::Ascending);
    assert_eq!(order, [2, 1, 0, 3], "negative, small, thousands, and the empty cell last");
    let desc = sort_order(&table, 0, SortDir::Descending);
    assert_eq!(desc, [0, 1, 2, 3], "an empty cell stays last either way");

    let english = drawn_table(&["Size"], &[&["1,200"], &["300"], &["2%"]]);
    assert_eq!(sort_order(&english, 0, SortDir::Ascending), [2, 1, 0], "2%, 300, then the grouped 1,200");
}

#[test]
fn date_columns_sort_chronologically_and_infer_the_order() {
    let iso = drawn_table(&["Date"], &[&["2026-03-02"], &["2025-12-31"], &["2026-01-04"]]);
    assert_eq!(sort_order(&iso, 0, SortDir::Ascending), [1, 2, 0]);

    let dmy = drawn_table(&["Date"], &[&["13/01/2026"], &["02/02/2026"], &["28/12/2025"]]);
    assert_eq!(sort_order(&dmy, 0, SortDir::Ascending), [2, 0, 1], "13 in the first place means d/m/y");

    let mdy = drawn_table(&["Date"], &[&["01/13/2026"], &["02/02/2026"]]);
    assert_eq!(sort_order(&mdy, 0, SortDir::Ascending), [0, 1], "13 in the second place means m/d/y");
}

#[test]
fn text_sorts_naturally_and_numbers_come_before_words() {
    let names = drawn_table(&["File"], &[&["item 10"], &["item 2"], &["item 1"]]);
    assert_eq!(sort_order(&names, 0, SortDir::Ascending), [2, 1, 0]);

    // A column of 4 filled cells: 3 numbers reach the 80% threshold, so the
    // odd word becomes text and sorts after the numbers.
    let mixed = drawn_table(&["Value"], &[&["9"], &["10"], &["11"], &["n/a"], &[""]]);
    assert_eq!(sort_order(&mixed, 0, SortDir::Ascending), [0, 1, 2, 3, 4]);
    assert!(!matches!(SortKey::Number(1.0), SortKey::Text(_)));
}

#[test]
fn a_stable_sort_keeps_equal_rows_in_document_order() {
    let table = drawn_table(&["Group"], &[&["b"], &["a"], &["a"], &["b"]]);
    assert_eq!(sort_order(&table, 0, SortDir::Ascending), [1, 2, 0, 3]);
}

#[test]
fn a_single_row_or_headless_table_does_not_sort() {
    let one = preview_of(drawn_table(&["A"], &[&["x"]]), 1000.0);
    assert!(!one.sortable(0), "one body row cannot be reordered");
    assert!(!one.sortable(1), "there is no second column");
    let empty = preview_of(drawn_table(&["A"], &[]), 1000.0);
    assert!(!empty.sortable(0), "a header alone has no rows to sort");
}

// ---- widths and freeze (V-11, V-18) --------------------------------------

#[test]
fn widths_fit_the_view_and_cap_the_growth() {
    assert_eq!(plan_widths(&[100.0, 100.0, 100.0], &[56.0; 3], 1000.0), [150.0, 150.0, 150.0], "never above 1.5×");
    assert_eq!(plan_widths(&[400.0, 400.0, 400.0], &[56.0; 3], 600.0), [200.0, 200.0, 200.0], "shrunk to fit");
    assert_eq!(
        plan_widths(&[400.0, 400.0], &[300.0, 300.0], 100.0),
        [400.0, 400.0],
        "below the minimum: 100% and scroll"
    );
    assert_eq!(
        plan_widths(&[360.0, 56.0], &[900.0, 56.0], 500.0),
        [900.0, 56.0],
        "a floor above the 360 pt cap still fits its column (OI-194)"
    );
    let fitted = plan_widths(&[400.0, 400.0, 400.0], &[350.0, 56.0, 56.0], 500.0);
    assert!((fitted[0] - 350.0).abs() < 0.01, "the floor column keeps its floor: {fitted:?}");
    assert!(fitted.iter().sum::<f32>() <= 500.01, "the other columns absorb the floor correction: {fitted:?}");
    assert!(fitted[1] >= 56.0 && fitted[2] >= 56.0, "every column keeps its own floor: {fitted:?}");
}

#[test]
fn a_token_wider_than_the_column_cap_grows_its_column_instead_of_clipping() {
    let plain = "word".repeat(40);
    let code = format!("base64Token{}", "x".repeat(140));
    let table = drawn_table(&["Token", "Kind"], &[&[plain.as_str(), "plain"], &[code.as_str(), "code"]]);

    // The floor follows the reading table: CSS min-content of the widest cell
    // in its own face, padding included, and not capped at MAX_COLUMN.
    let body = rune::TextStyle::new(15.0, 400.0);
    let padding = 2.0 * crate::tables::CELL_PAD + 2.0;
    let measured = rune::text::content_widths(&plain, &[], body).0 + padding;
    let code_floor = rune::text::content_widths(&code, &[], body).0 + padding;
    let minimums = minimum_widths(&table);
    assert!(minimums[0] > 360.0, "the token is wider than the cap: {}", minimums[0]);
    assert!(minimums[0] >= measured - 0.5, "the floor fits the whole plain token: {} vs {measured}", minimums[0]);
    assert!(
        minimums[0] >= code_floor - 0.5,
        "the floor fits the whole code token too: {} vs {code_floor}",
        minimums[0]
    );

    let preview = preview_of(table, 900.0);
    assert_eq!(natural_widths(&preview.table)[0], 360.0, "the natural width still caps at 360");
    assert!(preview.widths[0] > 360.0, "the planned column grows past the cap: {}", preview.widths[0]);
    assert!(preview.widths[0] >= minimums[0] - 0.5, "the column keeps the whole token");
    assert!(preview.overflow, "the grid is wider than the view and scrolls");
    assert!(preview.table_width > preview.available + 0.5, "the table overflows its view");
}

#[test]
fn a_wide_token_preview_renders_the_whole_token_inside_its_scroller() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let token = format!("base64Token{}", "x".repeat(140));
    let source = format!("# Wide token\n\n| Token | Kind |\n| - | - |\n| {token} | code |\n");
    state.open_synthetic("Wide token", &source);
    let model = state.active_tab().and_then(|tab| tab.view.reader.clone()).expect("the model");
    let table = lmdv_render::table_refs(&model).into_iter().next().expect("one table");
    state.select_table(table);
    let mut tx = Tx::default();
    state.open_table_preview(&mut tx);

    let elements = render(state);
    let scroll = elements
        .iter()
        .find(|element| element.key.as_deref() == Some(TABLE_PREVIEW_SCROLL))
        .expect("the preview's scroller");
    let cell = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("table-preview-head-0"))
        .expect("the first column's header cell");
    let grid = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("table-preview-grid"))
        .expect("the preview's grid");
    assert!(cell.rect[2] > 360.0, "the token's column grows past the 360 pt cap: {} wide", cell.rect[2]);
    assert!(grid.rect[2] >= cell.rect[2], "the grid holds its widest column: {} >= {}", grid.rect[2], cell.rect[2]);
    assert!(
        grid.rect[2] > scroll.rect[2] + 0.5,
        "the grid scrolls inside the panel instead of clipping: {} in {}",
        grid.rect[2],
        scroll.rect[2]
    );
}

#[test]
fn a_wide_preview_freezes_its_first_column_only_when_it_is_narrow() {
    // A 300-point window leaves 206 points: four minimum-width columns no
    // longer fit, so the preview opens at 100% and scrolls (V-18).
    let wide = drawn_table(
        &["A", "Notes", "Summary", "More"],
        &[&["x", &"n".repeat(200), &"s".repeat(200), &"m".repeat(200)]],
    );
    let preview = preview_of(wide, 300.0);
    assert!(preview.overflow, "the minimum widths no longer fit the view");
    assert!(preview.frozen, "a short first column holds while the rest scrolls");
    assert!(natural_widths(&preview.table).iter().all(|width| *width <= 360.0));

    let long_first = drawn_table(
        &["A very long first column name", "B", "C", "D"],
        &[&[&"z".repeat(200), &"b".repeat(200), &"c".repeat(200), &"d".repeat(200)]],
    );
    let preview = preview_of(long_first, 300.0);
    assert!(preview.overflow);
    assert!(!preview.frozen, "a first column over 35% of the view stays in the scroller");
}

// ---- opening and closing (V-01, V-14) ------------------------------------

#[test]
fn a_table_with_no_rows_does_not_open_a_preview() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Head only", "# Notes\n\nA page with a header-only table.\n");
    let table = drawn_table(&["A", "B"], &[]);
    assert!(table.rows.is_empty());
    state.select_table(table);

    let mut tx = Tx::default();
    assert!(!(crate::commands::lookup_command("table.preview").expect("command").enabled)(&state));
    state.open_table_preview(&mut tx);
    assert!(state.table_preview().is_none());
    assert!(state.ui.notice.as_ref().is_some_and(|notice| notice.text.contains("no rows")));

    let mut none = window(&temp);
    none.open_table_preview(&mut tx);
    assert!(none.table_preview().is_none());
    assert!(none.ui.notice.as_ref().is_some_and(|notice| notice.text.contains("action bar")));
}

#[test]
fn escape_clears_the_filter_before_it_closes_the_preview() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    let mut tx = Tx::default();

    state.table_preview_escape(&mut tx);
    let preview = state.table_preview().expect("the preview stays open");
    assert_eq!(preview.query.text, "");
    assert_eq!(preview.applied, "");
    assert_eq!(preview.shown().len(), 8);
    assert!(state.table_preview().is_some());

    state.table_preview_escape(&mut tx);
    assert!(state.table_preview().is_none(), "the second Escape closes");
}

#[test]
fn switching_tabs_or_closing_the_tab_closes_the_preview() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    let first = state.active_tab().map(|tab| tab.id).expect("tab");
    let second = state.open_synthetic("Other", "# Other\n");
    assert!(state.activate_tab(second));
    assert!(state.table_preview().is_none(), "a tab switch closes the preview");
    assert!(state.table_target().is_none(), "and forgets its table");

    assert!(state.activate_tab(first));
    assert!(state.table_preview().is_none(), "the preview does not come back with the tab");
    assert!(state.close_tab(first) == crate::window::CloseOutcome::Closed);
    assert!(state.table_preview().is_none());
}

#[test]
fn the_preview_commands_reset_filter_and_sort() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    let mut tx = Tx::default();
    let filter = crate::commands::lookup_command("table.filter-reset").expect("command");
    let sort = crate::commands::lookup_command("table.sort-reset").expect("command");
    assert!((filter.enabled)(&state));
    assert!((sort.enabled)(&state));

    assert!(state.run_command("table.sort-reset", &mut tx));
    let preview = state.table_preview().expect("preview");
    assert_eq!(preview.sort, None);
    assert_eq!(preview.shown().to_vec(), [0, 2], "the filter still hides the other rows");
    assert!(state.run_command("table.filter-reset", &mut tx));
    let preview = state.table_preview().expect("preview");
    assert_eq!(preview.shown().len(), 8);
    assert!(!(filter.enabled)(&state));
    assert!(!(sort.enabled)(&state));
}

// ---- the preview tree -----------------------------------------------------

#[test]
fn the_scene_draws_the_preview_grid_its_count_and_its_sort() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    assert_eq!(crate::SCENES.iter().filter(|(name, _)| *name == "table-preview").count(), 1);

    let elements = render(state);
    let drawn = keys(&elements);
    for key in [
        "table-preview",
        "table-preview-panel",
        "table-preview-query",
        "table-preview-count",
        "table-preview-scroll",
        "table-preview-grid",
        "table-preview-head-0",
        "table-preview-copy",
        "table-preview-close",
    ] {
        assert!(drawn.contains(&key), "missing {key}: {drawn:?}");
    }
    let panel = elements.iter().find(|element| element.key.as_deref() == Some("table-preview-panel")).expect("panel");
    assert_eq!(panel.role, "dialog");
    assert!(panel.label.as_deref().is_some_and(|label| label.starts_with("Table: Name")));
    let count = elements.iter().find(|element| element.key.as_deref() == Some("table-preview-count")).expect("count");
    assert_eq!(count.text.as_deref(), Some("2 of 8 rows"));
    let grid = elements.iter().find(|element| element.key.as_deref() == Some("table-preview-grid")).expect("grid");
    assert_eq!(grid.role, "grid");
    let headers: Vec<&str> = elements
        .iter()
        .filter(|element| element.role == "columnheader")
        .filter_map(|element| element.label.as_deref())
        .collect();
    assert_eq!(headers, ["Name", "Owner", "Amount", "Updated", "Notes", "Reference", "Summary", "Status"]);
    let name = elements.iter().find(|element| element.key.as_deref() == Some("table-preview-head-0")).expect("Name");
    assert!(name.focusable, "a sortable header takes the keyboard");
    let rows = elements
        .iter()
        .filter(|element| {
            element.role == "row"
                && element.key.as_deref().is_some_and(|key| {
                    key.strip_prefix('r')
                        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
                })
        })
        .count();
    assert_eq!(rows, 2, "only the two matching rows are mounted");
}

#[test]
fn clicking_outside_the_panel_closes_the_preview() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    assert!(runtime.state.table_preview().is_some());

    runtime.pointer_move(5.0, 45.0);
    runtime.pointer_down(5.0, 45.0);
    runtime.pointer_up(5.0, 45.0);
    runtime.frame(0.0);
    assert!(runtime.state.table_preview().is_none(), "the backdrop closes the preview");
}

#[test]
fn a_filter_with_no_matches_shows_the_message_and_the_count() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    state.set_table_filter("zzz");
    let elements = render(state);
    let empty = elements.iter().find(|element| element.key.as_deref() == Some("table-preview-empty")).expect("message");
    assert_eq!(empty.text.as_deref(), Some("No row contains “zzz”"));
    let count = elements.iter().find(|element| element.key.as_deref() == Some("table-preview-count")).expect("count");
    assert_eq!(count.text.as_deref(), Some("0 of 8 rows"));
}

#[test]
fn the_preview_is_modal_and_swallows_app_shortcuts() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    runtime.key(rune::KeyEvent { key: rune::Key::Function(1), mods: rune::Mods::default() });
    runtime.frame(0.0);
    assert!(runtime.state.help_view().is_none(), "F1 must not open Help behind the preview");
    assert!(runtime.state.table_preview().is_some(), "and must not close the preview");
}

#[test]
fn the_first_column_sticks_when_the_preview_scrolls_sideways() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Wide", "# Wide\n\nA page with a wide table.\n");
    let columns = 12usize;
    let head: Vec<String> = (0..columns).map(|column| format!("C{column}")).collect();
    let mut cells: Vec<String> = (0..columns).map(|column| format!("value {column} that is long")).collect();
    cells[0] = "v0".to_owned();
    let table = TableRef {
        block: "b1".to_owned(),
        index: 1,
        source: 0..1,
        line: 0,
        end_line: 3,
        align: vec![lmdv_md::Align::None; columns],
        head: head.iter().map(|cell| TableCell::plain(cell.as_str())).collect(),
        rows: vec![
            cells.iter().map(|cell| TableCell::plain(cell.as_str())).collect(),
            cells.iter().map(|cell| TableCell::plain(cell.as_str())).collect(),
        ],
        columns,
    };
    state.tables.viewport.set([500.0, 760.0]);
    state.select_table(table);
    let mut tx = Tx::default();
    state.open_table_preview(&mut tx);
    assert!(state.table_preview().is_some_and(|preview| preview.overflow && preview.frozen));

    let mut runtime = rune::Runtime::new(state, crate::view::view, (500.0, 760.0), rune::Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|_: &mut WindowState, tx: &mut Tx| {
        tx.scroll_into_view("table-preview-head-11");
    });
    for _ in 0..4 {
        runtime.frame(0.0);
    }
    let elements = runtime.elements();
    let first = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("table-preview-head-0"))
        .expect("the first header cell");
    assert!(first.stuck > 0.5, "the first column holds at the left edge: stuck {}", first.stuck);
    let last = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("table-preview-head-11"))
        .expect("the last header cell");
    assert!(last.stuck.abs() < 0.5, "the scrolled column moves");
}

#[test]
fn the_header_sticks_to_the_top_while_the_rows_scroll() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Long", "# Long\n\nA page with a long table.\n");
    let rows: Vec<Vec<String>> = (0..40).map(|row| vec![format!("row {row}"), format!("value {row}")]).collect();
    let table = TableRef {
        block: "b1".to_owned(),
        index: 1,
        source: 0..1,
        line: 0,
        end_line: 42,
        align: vec![lmdv_md::Align::None; 2],
        head: vec![TableCell::plain("Name"), TableCell::plain("Value")],
        rows: rows.iter().map(|row| row.iter().map(|cell| TableCell::plain(cell.as_str())).collect()).collect(),
        columns: 2,
    };
    state.select_table(table);
    let mut tx = Tx::default();
    state.open_table_preview(&mut tx);

    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 1.0));
    runtime.frame(0.0);
    runtime.update(|_: &mut WindowState, tx: &mut Tx| tx.scroll_to_y("table-preview-scroll", 300.0));
    for _ in 0..4 {
        runtime.frame(0.0);
    }
    let elements = runtime.elements();
    let header =
        elements.iter().find(|element| element.key.as_deref() == Some("table-preview-head")).expect("the header row");
    assert!(header.stuck > 0.5, "the header holds at the viewport top: stuck {}", header.stuck);
    let first = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("table-preview-head-0"))
        .expect("the first column header");
    assert!(first.rect[1] >= header.rect[1] - 0.5, "the header and its cells stay together");
}

// ---- zoom (V-12) ----------------------------------------------------------

#[test]
fn the_preview_zooms_in_steps_and_by_ctrl_wheel() {
    use crate::tables::{MAX_ZOOM, MIN_ZOOM, ROW_HEIGHT, ZOOM_STEP};

    let table = drawn_table(&["Name"], &[&["alpha"], &["beta"]]);
    let mut preview = preview_of(table, 1000.0);
    let planned = preview.widths.clone();
    let table_width = preview.table_width;

    assert!(preview.zoom_in());
    assert!((preview.zoom - ZOOM_STEP).abs() < 0.001);
    assert!((preview.drawn_width() - table_width * ZOOM_STEP).abs() < 0.01, "the grid scales with the text");
    assert!((preview.row_height() - ROW_HEIGHT * ZOOM_STEP).abs() < 0.01, "rows grow with the text");
    assert!(preview.column_width(0) > planned[0], "columns grow with the text");

    for _ in 0..10 {
        preview.zoom_in();
    }
    assert!((preview.zoom - MAX_ZOOM).abs() < 0.001, "never past 200%");
    for _ in 0..10 {
        preview.zoom_out();
    }
    assert!((preview.zoom - MIN_ZOOM).abs() < 0.001, "never below 50%");

    // Ctrl+wheel is exponential: 240 points of travel doubles or halves.
    preview.set_zoom(MIN_ZOOM);
    assert!(preview.zoom_by_wheel(-240.0));
    assert!((preview.zoom - 1.0).abs() < 0.001, "one turn doubles: {}", preview.zoom);
    assert!(preview.zoom_by_wheel(240.0));
    assert!((preview.zoom - MIN_ZOOM).abs() < 0.001, "and back");

    assert_eq!(preview.widths, planned, "the planned 100% columns are kept; only drawing scales");
    assert!(!preview.zoom_by_wheel(0.0), "no travel, no change");
}

#[test]
fn the_preview_zoom_keys_and_buttons_work_through_the_window() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    assert!(state.table_preview_actual_size(), "the scene's zoom resets for the key test");
    assert!((state.table_preview().expect("preview").zoom - 1.0).abs() < 0.001);

    let key = |text: &str| rune::KeyEvent { key: rune::Key::Text(text.to_owned()), mods: rune::Mods::default() };
    let mut tx = Tx::default();
    assert!(state.table_preview_key(&key("+"), &mut tx));
    assert!((state.table_preview().expect("preview").zoom - 1.25).abs() < 0.001);
    assert!(state.table_preview_key(&key("-"), &mut tx));
    assert!((state.table_preview().expect("preview").zoom - 1.0).abs() < 0.001);
    assert!(state.table_preview_key(&key("1"), &mut tx), "actual size is a no-op at 100%");
    assert!(state.table_preview_zoom(1));
    assert!((state.table_preview().expect("preview").zoom - 1.25).abs() < 0.001);
    assert!(state.table_preview_actual_size());
    assert!((state.table_preview().expect("preview").zoom - 1.0).abs() < 0.001);

    // A plain wheel over the preview is Rune's scroll, not a zoom.
    let plain = rune::WheelEvent::default();
    assert!(!state.table_preview_wheel(&plain, &mut tx));
    let mut ctrl = rune::WheelEvent::default();
    ctrl.dy = -120.0;
    ctrl.mods.ctrl = true;
    assert!(state.table_preview_wheel(&ctrl, &mut tx), "Ctrl+wheel zooms");
    assert!(state.table_preview().expect("preview").zoom > 1.0);
}

#[test]
fn a_resize_refits_the_columns_without_reopening() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Fitting", "# Fitting\n\nA page with a table.\n");
    let table = drawn_table(
        &["A", "B", "C", "D"],
        &[
            &["alpha beta gamma", "one two three", "four five six", "seven eight nine"],
            &["beta gamma", "two three", "five six", "eight nine"],
        ],
    );
    state.select_table(table);
    let mut tx = Tx::default();
    state.open_table_preview(&mut tx);
    state.set_table_filter("alpha");
    state.cycle_table_sort(0);
    let before = state.table_preview().expect("preview").widths.clone();
    assert!(
        (state.table_preview().expect("preview").available - crate::tables::preview_available(1100.0)).abs() < 0.01
    );

    state.tables.viewport.set([700.0, 760.0]);
    assert!(state.poll_tables(0.0, &mut tx), "the resize replans the columns");
    let preview = state.table_preview().expect("the preview stays open");
    assert!((preview.available - crate::tables::preview_available(700.0)).abs() < 0.01);
    assert_ne!(preview.widths, before, "the columns fit the new width");
    assert_eq!(preview.query.text, "alpha", "the filter survives");
    assert!(preview.sort.is_some(), "the sort survives");

    // The same width again is not a change.
    assert!(!state.poll_tables(0.0, &mut tx));
}

// ---- links in the preview (V-17) -----------------------------------------

#[test]
fn a_link_in_the_preview_closes_it_and_follows_the_destination() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Links", "# Links\n\n## Target\n\n| A |\n| - |\n| [jump](#target) |\n");
    let model = state.active_tab().and_then(|tab| tab.view.reader.clone()).expect("the model");
    let table = lmdv_render::table_refs(&model).into_iter().next().expect("one table");
    state.select_table(table);
    let mut tx = Tx::default();
    state.open_table_preview(&mut tx);

    let cell = state.table_preview().expect("preview").cell_data(false, 0, 0).clone();
    assert_eq!(cell.text, "jump");
    assert_eq!(cell.links.len(), 1);
    assert_eq!(cell.links[0].dest, "#target");

    state.preview_table_link("#target", &mut tx);
    assert!(state.table_preview().is_none(), "the preview closes before the link acts");
    assert!(state.reading.landing.is_some(), "the fragment jump ran as an article link would");
}

#[test]
fn a_table_with_a_fitting_floor_fits_the_reading_column_without_scrolling() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let token = "settings.waterUsageToDrainFlush";
    let prose = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
    let source = format!("| Key | Notes | More |\n| - | - | - |\n| `{token}` | {prose} | {prose} |\n");
    state.open_synthetic("Mixed widths", &source);
    let elements = render(state);
    let table = elements.iter().find(|element| element.key.as_deref() == Some("table")).expect("the table");
    assert!(table.rect[2] <= 664.5, "the table fits the 664 pt reading content width: {}", table.rect[2]);
    assert!(
        !elements
            .iter()
            .any(|element| { element.key.as_deref() == Some("scroll") && element.path.contains("table-block") }),
        "no horizontal table scroller or proxy bar is needed when the floors fit"
    );
    assert!(
        !elements.iter().any(|element| element.key.as_deref() == Some("table-proxy-bar")),
        "the wide-table proxy bar stays hidden"
    );
}

// ---- the reading column (OI-138) -----------------------------------------

#[test]
fn a_table_wider_than_the_reading_column_fits_the_column() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let long = "word".repeat(40);
    let source = format!("| A | B | C | D |\n| - | - | - | - |\n| {long} | {long} | {long} | {long} |\n");
    state.open_synthetic("Wide", &source);
    let elements = render(state);
    let scroll = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("scroll"))
        .expect("a table that cannot wrap scrolls inside the column");
    // R-02's 760 pt column keeps 48 pt a side: the scroller is the column's,
    // not the 1100 pt window's.
    assert!(scroll.rect[2] <= 664.5, "the scroller fits the reading column: {} wide", scroll.rect[2]);
    let table = elements.iter().find(|element| element.key.as_deref() == Some("table")).expect("the article's table");
    assert!(
        table.rect[2] > scroll.rect[2] + 0.5,
        "the table overflows that column and scrolls: {} in {}",
        table.rect[2],
        scroll.rect[2]
    );
    // Its longest word must not run over the next column: every column keeps
    // at least the width of the word it cannot break, and that floor is not
    // capped at the 360 pt a wrapped column grows to (OI-138).
    let word_width = rune::text::measure(&long, &[], lmdv_render::DocTheme::neutral(false).body, None).0;
    assert!(word_width > 360.0, "the fixture word is wider than the wrapped-column cap: {word_width}");
    assert!(
        table.rect[2] >= 4.0 * word_width,
        "every unbreakable column keeps at least its word: {} for {word_width} each",
        table.rect[2]
    );
}

#[test]
fn the_plus_and_minus_keys_zoom_the_open_preview() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    let before = runtime.state.table_preview().expect("preview").zoom;
    runtime.key(rune::KeyEvent { key: rune::Key::Text("+".to_owned()), mods: rune::Mods::default() });
    runtime.frame(0.0);
    let zoomed = runtime.state.table_preview().expect("preview").zoom;
    assert!((zoomed - before * 1.25).abs() < 0.001, "the key reaches the preview: {before} -> {zoomed}");
    runtime.key(rune::KeyEvent { key: rune::Key::Text("-".to_owned()), mods: rune::Mods::default() });
    runtime.frame(0.0);
    assert!((runtime.state.table_preview().expect("preview").zoom - before).abs() < 0.001);
}

#[test]
fn clicking_a_link_in_a_preview_cell_follows_it_and_closes_the_preview() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Links", "# Links\n\n## Target\n\n| A | B |\n| - | - |\n| [jump](#target) | plain |\n");
    let model = state.active_tab().and_then(|tab| tab.view.reader.clone()).expect("the model");
    let table = lmdv_render::table_refs(&model).into_iter().next().expect("one table");
    state.select_table(table);
    let mut tx = Tx::default();
    state.open_table_preview(&mut tx);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    let cell = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("table-preview-c0") && element.role == "gridcell")
        .expect("the link's cell");
    let (x, y) = (cell.rect[0] + 12.0, cell.rect[1] + cell.rect[3] * 0.5);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    assert!(runtime.state.table_preview().is_none(), "the preview closes on its link");
    assert!(runtime.state.reading.landing.is_some(), "and the destination was followed");
}

// ---- A-13: the preview's instructions, filter and sort semantics ---------

/// One node of the accessibility JSON, by element key.
fn a11y<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if node.get("key").and_then(|value| value.as_str()) == Some(key) {
        return Some(node);
    }
    node.get("children")?.as_array()?.iter().find_map(|child| a11y(child, key))
}

fn a11y_states(node: &serde_json::Value) -> Vec<&str> {
    node.get("states")
        .and_then(|value| value.as_array())
        .map(|states| states.iter().filter_map(|state| state.as_str()).collect())
        .unwrap_or_default()
}

#[test]
fn the_preview_announces_its_region_keys_filter_and_sort_state() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    let tree = crate::test_support::a11y_json(&runtime);

    // A-13: the region label is the full key list, read once.
    let region = a11y(&tree, "table-preview-scroll").expect("the scroll region");
    let name = region.get("name").and_then(|value| value.as_str()).expect("the region's label");
    assert!(name.contains("Table preview."), "{name}");
    for key in [
        "arrow keys",
        "Page Up",
        "Page Down",
        "plus and minus",
        "W fits the width",
        "1 shows the actual size",
        "Ctrl+F filters the rows",
        "Escape closes",
    ] {
        assert!(name.contains(key), "the instruction label names {key:?}: {name}");
    }

    let filter = a11y(&tree, "table-preview-query").expect("the filter field");
    assert_eq!(filter.get("name").and_then(|value| value.as_str()), Some("Filter rows"));
    assert_eq!(
        filter.get("shortcut").and_then(|value| value.as_str()),
        Some("Control+F"),
        "A-13: the filter carries aria-keyshortcuts"
    );

    // The count stays a polite live region while filtering.
    let count = a11y(&tree, "table-preview-count").expect("the count");
    assert!(a11y_states(count).contains(&"live-polite"), "the row count announces: {count}");
    assert_eq!(count.get("name").and_then(|value| value.as_str()), Some("2 of 8 rows"));

    // Sortable headers say their direction; the others still explain the click.
    let sorted = a11y(&tree, "table-preview-head-0").expect("the sorted header");
    assert_eq!(sorted.get("sort").and_then(|value| value.as_str()), Some("ascending"));
    let unsorted = a11y(&tree, "table-preview-head-1").expect("another header");
    assert!(unsorted.get("sort").is_none());
    assert_eq!(
        unsorted.get("description").and_then(|value| value.as_str()),
        Some(lmdv_i18n::t!("zoom.sortHint")),
        "A-13: the header's title explains what a click does"
    );
}

// ---- pinned scroll bars (OI-044) ------------------------------------------

#[test]
fn the_preview_scroll_bars_stay_pinned_while_the_grid_scrolls() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_preview(&mut state);

    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    let elements = runtime.elements();
    let find = |key: &str| {
        elements.iter().find(|element| element.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("missing {key}"))
    };

    // The kit wraps the viewport in a scroll *area*: both tracks are children
    // of that area, beside the viewport, never of the scrolling grid. This is
    // what makes them pinned rather than content-bound (OI-044).
    assert!(
        elements.iter().any(|e| e.key.as_deref() == Some("table-preview-scroll-scroll-area")),
        "the viewport sits in a scroll area"
    );
    let vertical = find("scroll-bar");
    let horizontal = find("scroll-bar-x");
    let viewport = find(TABLE_PREVIEW_SCROLL);
    let viewport_bottom = viewport.rect[1] + viewport.rect[3];
    let track_bottom = horizontal.rect[1] + horizontal.rect[3];
    assert!(
        (track_bottom - viewport_bottom).abs() < 20.0,
        "the horizontal bar hugs the viewport's bottom edge: {track_bottom} vs {viewport_bottom}"
    );
    let viewport_right = viewport.rect[0] + viewport.rect[2];
    let track_right = vertical.rect[0] + vertical.rect[2];
    assert!(
        (track_right - viewport_right).abs() < 20.0,
        "the vertical bar hugs the viewport's right edge: {track_right} vs {viewport_right}"
    );

    // Scrolling a late column into view moves the grid under the bars; the
    // viewport and both tracks keep their exact rectangles (the thumbs follow
    // through live values). `Runtime::wheel` only carries a vertical delta and
    // the filtered scene has no vertical overflow, so drive the horizontal axis
    // the same way the freeze test does.
    let column_before = find("table-preview-head-7").rect;
    let (viewport_before, horizontal_before, vertical_before) = (viewport.rect, horizontal.rect, vertical.rect);
    runtime.update(|_: &mut WindowState, tx: &mut Tx| tx.scroll_into_view("table-preview-head-7"));
    for _ in 0..8 {
        runtime.frame(1.0 / 60.0);
    }
    let after = runtime.elements();
    let find_after = |key: &str| {
        after
            .iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key} after scrolling"))
    };
    assert_eq!(find_after(TABLE_PREVIEW_SCROLL).rect, viewport_before, "the viewport stays put");
    assert_eq!(find_after("scroll-bar-x").rect, horizontal_before, "the horizontal bar stays pinned");
    assert_eq!(find_after("scroll-bar").rect, vertical_before, "the vertical bar stays pinned");
    assert_ne!(find_after("table-preview-head-7").rect, column_before, "the grid moved behind the pinned bars");

    // The bars are chrome: they never enter the accessibility tree.
    let tree = crate::test_support::a11y_json(&runtime);
    assert!(a11y(&tree, "scroll-bar-x").is_none(), "the scroll bar track is a11y-hidden");
}

// ---- performance benches (OI-054) -----------------------------------------

/// Deterministic mixed Markdown of roughly `target` bytes.
fn bench_source(target: usize) -> String {
    let unit = "# A heading\n\nA paragraph with **bold**, *emphasis*, `code` and a [link](https://example.invalid/p).\n\n| A | B |\n| - | - |\n| 1 | two |\n\n```rust\nfn main() { println!(\"hello\"); }\n```\n\n";
    let mut out = String::with_capacity(target + unit.len());
    while out.len() + unit.len() <= target {
        out.push_str(unit);
    }
    out
}

/// Print p50/p95/p99/max in milliseconds against the `docs/TESTING.md` budget.
/// No assertion: a regression is read from the printed numbers, as in the
/// repo's other ignored benchmarks (OI-068).
fn report_bench(label: &str, samples: &mut [f64], budget_ms: f64) {
    samples.sort_by(f64::total_cmp);
    let percentile = |q: f64| samples[((samples.len() - 1) as f64 * q) as usize];
    println!(
        "{label}: n={} p50={:.3} ms p95={:.3} ms p99={:.3} ms max={:.3} ms budget={budget_ms:.1} ms",
        samples.len(),
        percentile(0.50),
        percentile(0.95),
        percentile(0.99),
        samples[samples.len() - 1]
    );
}

#[test]
#[ignore = "bench: cargo test -p lmdv-app tables_tests::parse_500kb_bench --ignored --nocapture"]
fn parse_500kb_bench() {
    let source = bench_source(500 * 1024);
    println!("parse input: {} bytes", source.len());
    let mut samples = Vec::with_capacity(40);
    for _ in 0..40 {
        let started = std::time::Instant::now();
        let doc = lmdv_md::parse(&source);
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box(doc.blocks.len());
    }
    report_bench("parse 500 KB", &mut samples, 80.0);
}

#[test]
#[ignore = "bench: cargo test -p lmdv-app tables_tests::scroll_2000_blocks_bench --ignored --nocapture"]
fn scroll_2000_blocks_bench() {
    let mut source = String::with_capacity(2000 * 80);
    for index in 0..2000 {
        use std::fmt::Write;
        let _ = writeln!(source, "## Block {index}\n\nParagraph {index} with **bold** and `code`.\n");
    }
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("2k blocks", &source);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    println!(
        "scroll methodology: a full headless Runtime::frame per wheel tick (layout + text + draw CPU); \
         the 8 ms budget is the incremental scroll frame, so this is an upper bound, not the same metric"
    );
    let mut samples = Vec::with_capacity(120);
    for _ in 0..120 {
        runtime.wheel(320.0, 400.0, -120.0);
        let started = std::time::Instant::now();
        runtime.frame(1.0 / 60.0);
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    report_bench("scroll frame, 2k blocks", &mut samples, 8.0);
}

// ---- incremental scroll frame (OI-054) ------------------------------------

/// Two scroll costs on 2k blocks, timed on this thread's CPU clock.
///
/// `scroll_2000_blocks_bench` above times a whole headless `Runtime::frame`;
/// its first frame after a change includes view rebuild + commit + layout +
/// text, so it is an upper bound, not the 8 ms incremental-scroll budget in
/// `docs/TESTING.md`. Here the tree is warmed first and every sample is timed
/// on `CLOCK_THREAD_CPUTIME_ID` (Rune's `thread_cpu_mark`/`thread_cpu_since`,
/// the clock `thread_cpu_ms` uses under `frame-profile`, which lmdv does not
/// enable). `Runtime::stats.commits` counts view commits honestly:
///
/// * the reader measures its unscrolled document layout once per view build
///   with `Cx::layout`; `WindowState::poll` runs `refresh_reader_derived` every
///   frame to subtract the current scroll offset from those measurements for
///   headings, tables, footnotes, the reading anchor, section line and the
///   live progress hairline. Ordinary scrolling therefore asks for no view
///   rebuild on either the wheel-tick or glide frames;
/// * the wheel-tick frame runs `article_wheel`, which keeps its target
///   bookkeeping and forwards the notch through Rune's native path
///   (`Tx::forward_wheel_with`, `keep_handler(true)`). An ordinary notch
///   returns `true` with `Tx::live_only()` unless it released a heading pin or
///   cancelled a landing; the one expected commit in this phase is the
///   hairline mounting as the page first leaves the top (R-03's rare show);
/// * the glide-only frame follows a wheel with no further input. The scroll
///   offset moves as a runtime live value, so the handler requests no commit
///   and no scroll frame rebuilds the view. The panes are closed so the
///   outline's scroll-spy reveal (O-03, a discrete per-heading commit when it
///   is open) is not part of the reader's scroll cost.
///
/// Headless timing excludes GPU upload and presentation from both.
#[test]
#[ignore = "bench: cargo test -p lmdv-app --profile perf tables_tests::scroll_incremental_2000_blocks_bench -- --ignored --nocapture"]
fn scroll_incremental_2000_blocks_bench() {
    let mut source = String::with_capacity(2000 * 80);
    for index in 0..2000 {
        use std::fmt::Write;
        let _ = writeln!(source, "## Block {index}\n\nParagraph {index} with **bold** and `code`.\n");
    }
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("2k blocks", &source);
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
    runtime.poll = Some(|state: &mut WindowState, now, tx| state.poll(now, tx));

    // Build the retained tree, hover the article, then settle timers/animations
    // so no first-frame work lands in a sample. Release check_live_only so a
    // debug build cannot inject its self-check commit into the counts.
    runtime.frame(0.0);
    runtime.check_live_only(false);
    runtime.pointer_move(320.0, 400.0);
    for _ in 0..12 {
        runtime.frame(1.0 / 60.0);
    }
    let start_offset = runtime.state.reading.scroll.get().offset;

    println!(
        "scroll methodology: thread CPU per frame (CLOCK_THREAD_CPUTIME_ID via \
         rune::thread_cpu_mark/since); wheel notches go through article_wheel and Rune's \
         native forwarded notch path (ordinary notches ask for Tx::live_only); \
         Runtime::stats.commits counts view commits while the reader's unscrolled layout \
         is derived in poll without rebuilding the view; panes closed, headless, so GPU \
         upload and presentation are excluded"
    );

    // Phase A: a wheel notch per frame through the article's on_wheel handler.
    // The handler forwards each notch natively and asks for live-only on
    // ordinary notches; the scroll-invariant reader should commit no view
    // build, apart from at most the one rare hairline-show frame as the first
    // notch leaves the top.
    const FRAMES: usize = 120;
    let mut wheel_samples = Vec::with_capacity(FRAMES);
    let mut wheel_commit_frames = 0usize;
    let mut wheel_commits = 0u64;
    let mut max_offset = start_offset;
    for index in 0..FRAMES {
        let dy = if index < FRAMES / 2 { -120.0 } else { 120.0 };
        let commits = runtime.stats.commits;
        let mark = rune::thread_cpu_mark().expect("a thread CPU clock on Linux");
        runtime.wheel_event(WheelEvent::new(0.0, dy).at(320.0, 400.0).notch(true));
        runtime.frame(1.0 / 60.0);
        let cpu = rune::thread_cpu_since(mark).expect("a thread CPU clock on Linux") / 1e6;
        let delta = runtime.stats.commits - commits;
        if delta > 0 {
            wheel_commit_frames += 1;
            wheel_commits += delta;
        }
        wheel_samples.push(cpu);
        max_offset = max_offset.max(runtime.state.reading.scroll.get().offset);
    }
    assert!(
        max_offset > start_offset + 100.0,
        "the wheel actually scrolled the article: {start_offset} -> {max_offset}"
    );
    report_bench("wheel tick + frame, 2k blocks (thread CPU)", &mut wheel_samples, 8.0);
    println!(
        "wheel-tick frames with a view commit (Runtime::stats.commits): {wheel_commit_frames}/{FRAMES} \
         (total commits: {wheel_commits})"
    );
    assert!(
        wheel_commit_frames <= 1,
        "wheel ticks must not rebuild the reader view; {wheel_commit_frames}/{FRAMES} committed \
         ({wheel_commits} commits; only the hairline's first show from the top is expected)"
    );

    // Phase B: one wheel, then frames with no further input. The glide's scroll
    // offset is a runtime live value, so the handler requests no commit and the
    // scroll-invariant reader refreshes its derived state without a view
    // rebuild: 0 commits expected on every glide frame. Alternate direction so
    // the glide never parks at an edge; only frames after the handler are
    // timed.
    const GLIDE: usize = 16;
    const CYCLES: usize = 8;
    let mut glide_samples = Vec::with_capacity(GLIDE * CYCLES);
    let mut glide_commit_frames = 0usize;
    let mut glide_commits = 0u64;
    for cycle in 0..CYCLES {
        let dy = if cycle % 2 == 0 { -120.0 } else { 120.0 };
        runtime.wheel_event(WheelEvent::new(0.0, dy).at(320.0, 400.0).notch(true));
        runtime.frame(1.0 / 60.0); // dispatch the handler; not measured
        for _ in 0..GLIDE {
            let commits = runtime.stats.commits;
            let mark = rune::thread_cpu_mark().expect("a thread CPU clock on Linux");
            runtime.frame(1.0 / 60.0);
            let cpu = rune::thread_cpu_since(mark).expect("a thread CPU clock on Linux") / 1e6;
            let delta = runtime.stats.commits - commits;
            if delta > 0 {
                glide_commit_frames += 1;
                glide_commits += delta;
            }
            glide_samples.push(cpu);
        }
    }
    report_bench("glide-only scroll frame, 2k blocks (thread CPU)", &mut glide_samples, 8.0);
    println!(
        "glide-only frames with a view commit (Runtime::stats.commits): {glide_commit_frames}/{} \
         (total commits: {glide_commits})",
        glide_samples.len()
    );
    assert_eq!(
        glide_commit_frames,
        0,
        "glide frames must not rebuild the reader view ({} commits on {} frames)",
        glide_commits,
        glide_samples.len()
    );
}
