//! OI-250 tests: raw GFM cell extraction/serialization, the one-field grid
//! editor, its journal, clipboard, write-back and the headless tree proof.

use lmdv_md::Align;
use rune::{ClipboardContent, ElementInfo, Key, KeyEvent, Mods, Tx};
use tempfile::TempDir;

use crate::table_grid::{
    TABLE_GRID_DONE, TABLE_GRID_GRID, TABLE_GRID_KEY, TABLE_GRID_PANEL, TABLE_GRID_SCROLL, escape_cell,
    parse_grid_source, split_row_cells, table_grid_cell_key, table_grid_input_key, table_grid_row_key,
};
use crate::test_support;
use crate::window::WindowState;

const TABLE: &str = r#"# Notes

| Name | Role | Notes |
| :--- | :---: | ---: |
| Alpha | **Owner** | a \| b |
| Beta | Member | `code \| pipe` |
| Gamma | Guest | plain |

After.
"#;

fn window(temp: &TempDir) -> WindowState {
    WindowState::new(test_support::shared(temp))
}

fn first_table(state: &mut WindowState, source: &str) -> lmdv_render::TableRef {
    state.open_synthetic("Table", source);
    let model = state.active_tab().and_then(|tab| tab.view.reader.clone()).expect("model");
    lmdv_render::table_refs(&model).into_iter().next().expect("table")
}

fn open_grid(state: &mut WindowState, source: &str) -> Tx {
    let table = first_table(state, source);
    state.select_table(table);
    let mut tx = Tx::default();
    state.open_table_grid(&mut tx);
    tx
}

fn key(code: Key) -> KeyEvent {
    KeyEvent { key: code, mods: Mods::default() }
}

fn command(letter: char, shift: bool) -> KeyEvent {
    KeyEvent { key: Key::Command(letter), mods: Mods { cmd: true, ctrl: true, shift, ..Mods::default() } }
}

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

// ---- raw cell source ------------------------------------------------------

#[test]
fn raw_cells_keep_escapes_inline_markup_code_spans_and_alignment() {
    let doc = lmdv_md::parse(TABLE);
    let table = lmdv_render::table_refs(&doc).into_iter().next().expect("table");
    let grid = parse_grid_source(TABLE, &table).expect("the table reads");
    assert_eq!(grid.prefix, "");
    assert_eq!(grid.delimiter, "| :--- | :---: | ---: |", "the alignment row is kept verbatim");
    assert_eq!(grid.align, [Align::Left, Align::Center, Align::Right]);
    assert_eq!(
        grid.rows,
        vec![
            vec!["Name".to_owned(), "Role".to_owned(), "Notes".to_owned()],
            vec!["Alpha".to_owned(), "**Owner**".to_owned(), r"a \| b".to_owned()],
            vec!["Beta".to_owned(), "Member".to_owned(), r"`code \| pipe`".to_owned()],
            vec!["Gamma".to_owned(), "Guest".to_owned(), "plain".to_owned()],
        ]
    );
    let serialized = grid.serialize(&grid.rows);
    assert_eq!(
        serialized,
        "| Name | Role | Notes |\n| :--- | :---: | ---: |\n| Alpha | **Owner** | a \\| b |\n| Beta | Member | `code \\| pipe` |\n| Gamma | Guest | plain |\n",
        "unchanged raw cells and the delimiter row round-trip"
    );
    // The serialized form parses to the same raw cells again.
    let reparsed_doc = lmdv_md::parse(&serialized);
    let reparsed_table = lmdv_render::table_refs(&reparsed_doc).into_iter().next().expect("reparsed table");
    let reparsed = parse_grid_source(&serialized, &reparsed_table).expect("reparse");
    assert_eq!(reparsed.rows, grid.rows);
    assert_eq!(reparsed.align, grid.align);
}

#[test]
fn escaping_a_typed_pipe_and_a_trailing_backslash_round_trips() {
    let doc = lmdv_md::parse(TABLE);
    let table = lmdv_render::table_refs(&doc).into_iter().next().expect("table");
    let grid = parse_grid_source(TABLE, &table).expect("the table reads");
    let mut rows = grid.rows.clone();
    rows[1][2] = "a | b".to_owned();
    rows[2][2] = "trail \\".to_owned();
    let serialized = grid.serialize(&rows);
    assert!(serialized.contains("| a \\| b |"), "an unescaped pipe is escaped: {serialized}");
    assert!(serialized.contains("| trail \\\\ |"), "a trailing backslash is doubled: {serialized}");
    let reparsed_doc = lmdv_md::parse(&serialized);
    let reparsed_table = lmdv_render::table_refs(&reparsed_doc).into_iter().next().expect("reparsed table");
    let reparsed = parse_grid_source(&serialized, &reparsed_table).expect("reparse");
    assert_eq!(reparsed.rows[1][2], r"a \| b");
    assert_eq!(reparsed.rows[2][2], r"trail \\");

    // Split treats only unescaped pipes as delimiters.
    assert_eq!(split_row_cells(r"| a \| b | c |"), vec![r"a \| b".to_owned(), "c".to_owned()]);
    assert_eq!(escape_cell(r"**bold**"), "**bold**");
    assert_eq!(escape_cell(r"already \| escaped"), r"already \| escaped");
}

#[test]
fn indented_tables_preserve_their_prefix_and_nested_containers_are_refused() {
    // An indented top-level table keeps its leading spaces on every row.
    let indented = "  | A | B |\n  | --- | --- |\n  | 1 | 2 |\n";
    let doc = lmdv_md::parse(indented);
    let table = lmdv_render::table_refs(&doc).into_iter().next().expect("indented table");
    let grid = parse_grid_source(indented, &table).expect("indented top-level table");
    assert_eq!(grid.prefix, "  ");
    assert!(grid.serialize(&grid.rows).starts_with("  | A | B |\n  | --- | --- |\n"));

    // A table inside a list-with-quote cannot have one common prefix, so it is
    // refused with a clear notice and never opened or corrupted.
    let nested = "> - | A | B |\n>   | --- | --- |\n>   | 1 | 2 |\n";
    let doc = lmdv_md::parse(nested);
    let table = lmdv_render::table_refs(&doc).into_iter().next().expect("nested table is parsed");
    assert_eq!(parse_grid_source(nested, &table), Err(crate::table_grid::GridOpenError::Unsupported));

    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let table = first_table(&mut state, nested);
    state.select_table(table);
    let mut tx = Tx::default();
    lmdv_i18n::with_locale("en", || {
        state.open_table_grid(&mut tx);
        assert!(state.table_grid().is_none(), "a nested table does not open the grid");
        let notice = state.ui.notice.as_ref().map(|notice| notice.text.clone()).unwrap_or_default();
        assert!(notice.contains("lists, quotes or footnotes"), "clear refusal notice: {notice}");
    });
}

#[test]
fn a_uniform_quote_table_preserves_its_quote_prefix() {
    let quoted = "> | A | B |\n> | --- | --- |\n> | 1 | 2 |\n";
    let doc = lmdv_md::parse(quoted);
    let table = lmdv_render::table_refs(&doc).into_iter().next().expect("quote table");
    let grid = parse_grid_source(quoted, &table).expect("a uniform quote prefix round-trips");
    assert_eq!(grid.prefix, "> ");
    assert_eq!(grid.serialize(&grid.rows), quoted);
}

// ---- navigation, commit, undo journal -------------------------------------

#[test]
fn tab_enter_escape_and_undo_redo_walk_cells_as_coherent_steps() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let mut tx = open_grid(&mut state, TABLE);
    let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");

    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.active, (0, 0));
        assert!(grid.editing, "the grid opens ready to type");
        assert!(grid.edit.focused);
        assert_eq!(grid.rows.len(), 4);
        assert_eq!(grid.columns, 3);
        assert_eq!(grid.journal.len(), 0);
    }

    // Typing edits the active cell; Tab commits it and moves horizontally.
    state.tables.grid.as_mut().unwrap().edit.replace_text("Title".to_owned());
    assert!(state.grid_cell_key(&key(Key::Tab), &mut tx));
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.active, (0, 1));
        assert_eq!(grid.rows[0][0], "Title");
        assert_eq!(grid.journal.len(), 1);
        assert_eq!(grid.edit.text, "Role", "the new active cell's raw text is loaded");
    }
    assert!(doc.text().text().contains("| Title | Role | Notes |"));

    // Enter commits and moves vertically.
    state.tables.grid.as_mut().unwrap().edit.replace_text("Kind".to_owned());
    assert!(state.grid_cell_key(&key(Key::Enter), &mut tx));
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.active, (1, 1));
        assert_eq!(grid.rows[0][1], "Kind");
        assert_eq!(grid.journal.len(), 2);
        assert_eq!(grid.edit.text, "**Owner**");
    }

    // Shift+Tab commits and moves back to the previous cell in the linear grid.
    state.tables.grid.as_mut().unwrap().edit.replace_text("Admin".to_owned());
    assert!(state.grid_cell_key(&KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } }, &mut tx));
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.active, (1, 0), "Shift+Tab goes back from row 1 column 1");
        assert_eq!(grid.rows[1][1], "Admin");
        assert_eq!(grid.journal.len(), 3);
    }
    assert!(doc.text().text().contains("| Alpha | Admin | a \\| b |"));

    // Ctrl+Z walks the app journal across cells, updating the document.
    assert!(state.grid_cell_key(&command('z', false), &mut tx));
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.active, (1, 1), "undo focuses the cell it restored");
        assert_eq!(grid.rows[1][1], "**Owner**");
        assert_eq!(grid.journal.len(), 2);
        assert_eq!(grid.redo.len(), 1);
    }
    assert!(!doc.text().text().contains("Admin"));
    assert!(state.grid_cell_key(&command('z', false), &mut tx));
    assert_eq!(state.table_grid().expect("grid").rows[0][1], "Role");
    assert!(!doc.text().text().contains("Kind"));

    // Ctrl+Shift+Z redoes coherently.
    assert!(state.grid_cell_key(&command('z', true), &mut tx));
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[0][1], "Kind");
        assert_eq!(grid.active, (0, 1));
    }
    assert!(doc.text().text().contains("| Title | Kind | Notes |"));

    // Uncommitted typing is reverted first, without adding a journal step.
    state.tables.grid.as_mut().unwrap().edit.replace_text("Temporary".to_owned());
    let journal = state.table_grid().expect("grid").journal.len();
    assert!(state.grid_cell_key(&command('z', false), &mut tx));
    assert_eq!(state.table_grid().expect("grid").edit.text, "Kind");
    assert_eq!(state.table_grid().expect("grid").journal.len(), journal);
    assert!(!doc.text().text().contains("Temporary"));

    // Escape leaves edit mode but keeps the grid open.
    assert!(state.grid_cell_key(&key(Key::Escape), &mut tx));
    {
        let grid = state.table_grid().expect("grid remains open");
        assert!(!grid.editing);
        assert!(!grid.edit.focused);
    }
}

#[test]
fn clicking_commits_activates_and_double_clicking_and_typing_edit_the_cell() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let _tx = open_grid(&mut state, TABLE);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1280.0, 900.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    let cell_rect = |runtime: &rune::Runtime<WindowState>, row: usize, column: usize| {
        let key = table_grid_cell_key(row, column);
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("missing cell {key}"))
            .rect
    };
    // Clicking another cell while editing commits the current edit, activates
    // the clicked cell and leaves edit mode.
    {
        let grid = runtime.state.tables.grid.as_mut().expect("grid");
        grid.edit.replace_text("Name2".to_owned());
    }
    let target = cell_rect(&runtime, 1, 0);
    let (x, y) = (target[0] + 12.0, target[1] + target[3] * 0.5);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(1.0 / 60.0);
    {
        let grid = runtime.state.table_grid().expect("grid");
        assert_eq!(grid.active, (1, 0));
        assert_eq!(grid.rows[0][0], "Name2", "the previous cell committed");
        assert!(!grid.editing);
    }
    // Double-click enters edit mode and focuses that cell's textbox.
    for _ in 0..2 {
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
    }
    runtime.frame(1.0 / 60.0);
    {
        let grid = runtime.state.table_grid().expect("grid");
        assert_eq!(grid.active, (1, 0));
        assert!(grid.editing);
        assert!(grid.edit.focused);
    }
    let focused = runtime.elements().into_iter().find(|element| element.focused).and_then(|element| element.key);
    assert_eq!(focused.as_deref(), Some(table_grid_input_key(1, 0).as_str()));

    // Typing reaches the active cell's field; Tab commits it and moves on.
    runtime.key(key(Key::End));
    runtime.frame(1.0 / 60.0);
    runtime.key(KeyEvent { key: Key::Text("X".to_owned()), mods: Mods::default() });
    runtime.frame(1.0 / 60.0);
    assert_eq!(runtime.state.table_grid().expect("grid").edit.text, "AlphaX");
    runtime.key(key(Key::Tab));
    runtime.frame(1.0 / 60.0);
    {
        let grid = runtime.state.table_grid().expect("grid");
        assert_eq!(grid.active, (1, 1));
        assert_eq!(grid.rows[1][0], "AlphaX");
        assert_eq!(grid.journal.len(), 2);
    }
    let doc = runtime.state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
    assert!(doc.text().text().contains("| AlphaX | **Owner** | a \\| b |"));
}

#[test]
fn navigation_clamps_and_a_key_enters_edit_mode() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let mut tx = open_grid(&mut state, TABLE);
    assert!(state.grid_cell_key(&key(Key::Escape), &mut tx));
    assert!(!state.table_grid().expect("grid").editing);

    // In navigation mode arrows move the active cell without editing it.
    assert!(state.table_grid_key(&key(Key::Down), &mut tx));
    assert!(state.table_grid_key(&key(Key::Right), &mut tx));
    assert_eq!(state.table_grid().expect("grid").active, (1, 1));
    assert!(!state.table_grid().expect("grid").editing);

    // Shift+Right extends a range for clipboard operations.
    assert!(
        state.table_grid_key(&KeyEvent { key: Key::Right, mods: Mods { shift: true, ..Mods::default() } }, &mut tx)
    );
    let grid = state.table_grid().expect("grid");
    assert_eq!(
        grid.selection_range().map(|range| (range.start_row, grid.active, range.end_column)),
        Some((1, (1, 2), 2))
    );

    // A plain arrow collapses the range and moves to the last row's Notes cell.
    assert!(state.table_grid_key(&key(Key::Down), &mut tx));
    assert!(state.table_grid_key(&key(Key::Down), &mut tx));
    let grid = state.table_grid().expect("grid");
    assert_eq!(grid.active, (3, 2));
    assert!(grid.range.is_none());

    // A printable key enters edit mode and inserts the character; arrows in
    // the field are left to Rune's caret movement.
    assert!(state.table_grid_key(&key(Key::Text("!".to_owned())), &mut tx));
    let grid = state.table_grid().expect("grid");
    assert!(grid.editing);
    assert_eq!(grid.edit.text, "plain!");
}

// ---- clipboard ------------------------------------------------------------

#[test]
fn pasting_tsv_fills_a_range_as_one_journal_step_and_copy_cut_use_tsv() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let mut tx = open_grid(&mut state, TABLE);
    let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");

    {
        let grid = state.tables.grid.as_mut().unwrap();
        grid.active = (1, 1);
        grid.load_active_edit();
    }
    assert!(!state.grid_paste(&ClipboardContent::new("plain"), &mut tx), "single-cell paste stays with the field");
    let pasted = ClipboardContent::new("A\tB\nC\tD");
    assert!(state.grid_paste(&pasted, &mut tx));
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[1][1], "A");
        assert_eq!(grid.rows[1][2], "B");
        assert_eq!(grid.rows[2][1], "C");
        assert_eq!(grid.rows[2][2], "D");
        assert_eq!(grid.journal.len(), 1, "the whole TSV paste is one undo step");
        let range = grid.selection_range().expect("pasted range");
        assert_eq!((range.start_row, range.start_column, range.end_row, range.end_column), (1, 1, 2, 2));
    }
    assert!(doc.text().text().contains("| Alpha | A | B |\n| Beta | C | D |"));

    let copied = state.grid_copy(false, &mut tx).expect("copy content");
    assert_eq!(copied.text(), "A\tB\nC\tD");
    let cut = state.grid_copy(true, &mut tx).expect("cut content");
    assert_eq!(cut.text(), "A\tB\nC\tD");
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[1][1], "");
        assert_eq!(grid.rows[2][2], "");
        assert_eq!(grid.journal.len(), 2, "cut is one coherent step");
    }
    assert!(doc.text().text().contains("| Alpha |  |  |\n| Beta |  |  |"));

    assert!(state.grid_undo(&mut tx));
    assert_eq!(state.table_grid().expect("grid").rows[1][1], "A");
    assert!(state.grid_undo(&mut tx));
    assert_eq!(state.table_grid().expect("grid").rows[1][1], "**Owner**");
    assert!(doc.text().text().contains("| Alpha | **Owner** | a \\| b |"));

    // Piping a raw Markdown pipe through a pasted cell is escaped on write-back.
    {
        let grid = state.tables.grid.as_mut().unwrap();
        grid.active = (1, 2);
        grid.load_active_edit();
    }
    assert!(state.grid_paste(&ClipboardContent::new("x|y\tz"), &mut tx));
    assert!(doc.text().text().contains("x\\|y"));
}

#[test]
fn clipboard_handlers_are_wired_into_the_cell_textbox() {
    let temp = TempDir::new().unwrap();
    let state = window(&temp);
    let board = rune::clipboard::memory();
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1280.0, 900.0), rune::Env::new(true, 2.0));
    runtime.use_clipboard(&board);
    runtime.update(|state: &mut WindowState, tx: &mut Tx| {
        let table = first_table(state, TABLE);
        state.select_table(table);
        state.open_table_grid(tx);
    });
    runtime.frame(0.0);
    runtime.update(|state: &mut WindowState, tx: &mut Tx| {
        state.grid_enter_edit(tx);
        // A non-empty field selection makes Rune invoke the field's
        // on_input_copy hook; the hook still copies the active cell as TSV.
        if let Some(grid) = state.tables.grid.as_mut() {
            grid.edit.set_selection(0, 2);
        }
    });
    runtime.frame(0.0);
    // Copy the active cell through the focused cell field's on_input_copy.
    runtime.key(command('c', false));
    runtime.frame(0.0);
    assert_eq!(board.content().expect("copied").text(), "Name");

    // Paste TSV into the active cell through on_input_paste.
    runtime.update(|state: &mut WindowState, tx: &mut Tx| {
        let grid = state.tables.grid.as_mut().expect("grid");
        grid.active = (1, 1);
        state.grid_enter_edit(tx);
    });
    runtime.frame(0.0);
    board.set_content(ClipboardContent::new("X\tY\nZ\tW"));
    runtime.update(|_: &mut WindowState, tx: &mut Tx| tx.request_paste());
    runtime.frame(0.0);
    runtime.frame(0.0);
    let grid = runtime.state.table_grid().expect("grid");
    assert_eq!(grid.rows[1][1], "X");
    assert_eq!(grid.rows[1][2], "Y");
    assert_eq!(grid.rows[2][1], "Z");
    assert_eq!(grid.rows[2][2], "W");
}

#[test]
fn the_table_edit_command_opens_the_grid_and_the_bar_offers_it() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let mut tx = Tx::default();
    let command = crate::commands::lookup_command("table.edit").expect("the command exists");
    assert!(!(command.enabled)(&state), "disabled with no table");
    let table = first_table(&mut state, TABLE);
    state.select_table(table);
    assert!((command.enabled)(&state));
    assert!(state.run_command("table.edit", &mut tx));
    assert!(state.table_grid().is_some());
    let elements = {
        let state = state;
        let mut runtime = rune::Runtime::new(state, crate::view::view, (1280.0, 900.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.elements()
    };
    assert!(
        elements.iter().any(|element| {
            element.key.as_deref().is_some_and(|key| key.starts_with("table-edit-")) && element.role == "button"
        }),
        "the table action bar has an Edit table button"
    );
}

// ---- write-back / revision guard ------------------------------------------

#[test]
fn viewer_writes_the_table_back_dirty_and_reparse_preview() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.shared.set_headless();
    let mut tx = open_grid(&mut state, TABLE);
    let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
    let before_revision = doc.revision();
    {
        let grid = state.tables.grid.as_mut().unwrap();
        grid.active = (1, 0);
        grid.load_active_edit();
        grid.edit.replace_text("Alpha2".to_owned());
    }
    assert!(state.grid_commit_edit(&mut tx));
    assert_ne!(doc.revision(), before_revision);
    assert!(doc.text().text().contains("| Alpha2 | **Owner** | a \\| b |"));
    let tab = state.active_tab().expect("tab");
    assert!(tab.view.dirty);
    let model = tab.view.reader.clone().expect("headless reparse refreshed the preview");
    let table = lmdv_render::table_refs(&model).into_iter().next().expect("table");
    assert_eq!(table.rows[0][0].text, "Alpha2");
}

#[test]
fn editor_mode_writes_through_the_editor_session_without_saving() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let mut tx = Tx::default();
    let table = first_table(&mut state, TABLE);
    state.select_table(table);
    assert!(state.enter_editor(None, &mut tx));
    assert!(state.active_tab().and_then(|tab| tab.view.editor.as_ref()).is_some());
    state.open_table_grid(&mut tx);
    assert!(state.table_grid().is_some());
    let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
    {
        let grid = state.tables.grid.as_mut().unwrap();
        grid.active = (2, 0);
        grid.load_active_edit();
        grid.edit.replace_text("Beta2".to_owned());
    }
    assert!(state.grid_commit_edit(&mut tx));
    assert!(doc.text().text().contains("| Beta2 | Member | `code \\| pipe` |"));
    let tab = state.active_tab().expect("tab");
    assert!(tab.view.dirty);
    assert!(tab.view.preview_pending);
    let editor = tab.view.editor.as_ref().expect("editor");
    assert!(editor.text().contains("Beta2"));
    assert_eq!(doc.text().text(), editor.text());
    assert!(!state.editor.after_save.contains_key(&doc.id), "editor saves stay explicit");
}

#[test]
fn a_revision_mismatch_refuses_the_write_and_closes_a_stale_grid() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let mut tx = open_grid(&mut state, TABLE);
    let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
    // An external edit changes the revision under the open grid.
    doc.apply(0..0, "X");
    let text_before = doc.text().text().to_owned();
    {
        let grid = state.tables.grid.as_mut().unwrap();
        grid.edit.replace_text("Blocked".to_owned());
    }
    assert!(!state.grid_commit_edit(&mut tx), "a stale grid never overwrites the document");
    assert_eq!(doc.text().text(), text_before);
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[0][0], "Name");
        assert!(grid.journal.is_empty());
    }
    assert!(state.ui.notice.as_ref().is_some_and(|notice| notice.text.contains("changed")));

    assert!(state.poll_tables(0.0, &mut tx));
    assert!(state.table_grid().is_none(), "the stale grid closes on the next poll");
}

// ---- headless scene / tree proof ------------------------------------------

#[test]
fn the_scene_draws_grid_roles_indices_and_the_edited_cell_committed_back() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_grid(&mut state);
    assert_eq!(crate::SCENES.iter().filter(|(name, _)| *name == "table-grid").count(), 1);
    assert_eq!(state.table_grid().expect("grid").rows[1][1], "**Edited**");
    {
        let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
        assert!(doc.text().text().contains("| Alpha | **Edited** | a \\| b |"), "edited cell is in the document");
    }

    let mut runtime = rune::Runtime::new(state, crate::view::view, (1280.0, 900.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    let elements = runtime.elements();
    let keys: Vec<&str> = elements.iter().filter_map(|element| element.key.as_deref()).collect();
    let row0 = table_grid_row_key(0);
    let row1 = table_grid_row_key(1);
    let cell00 = table_grid_cell_key(0, 0);
    let cell11 = table_grid_cell_key(1, 1);
    let input11 = table_grid_input_key(1, 1);
    for key in [
        TABLE_GRID_KEY,
        TABLE_GRID_PANEL,
        TABLE_GRID_GRID,
        TABLE_GRID_SCROLL,
        TABLE_GRID_DONE,
        row0.as_str(),
        row1.as_str(),
        cell00.as_str(),
        cell11.as_str(),
        input11.as_str(),
    ] {
        assert!(keys.contains(&key), "missing {key}: {keys:?}");
    }
    assert!(keys.iter().any(|key| key.starts_with("table-edit-")), "the table bar keeps its Edit table entry point");
    let grid = elements.iter().find(|element| element.key.as_deref() == Some(TABLE_GRID_GRID)).expect("grid");
    assert_eq!(grid.role, "grid");
    let row =
        elements.iter().find(|element| element.key.as_deref() == Some(table_grid_row_key(1).as_str())).expect("row");
    assert_eq!(row.role, "row");
    let cell = elements
        .iter()
        .find(|element| element.key.as_deref() == Some(table_grid_cell_key(1, 1).as_str()))
        .expect("edited cell");
    assert_eq!(cell.role, "gridcell");
    assert_eq!(cell.label.as_deref(), Some("Row 2, column 2"));
    assert!(cell.item_selected, "the active cell is selected");
    let input = elements
        .iter()
        .find(|element| element.key.as_deref() == Some(table_grid_input_key(1, 1).as_str()))
        .expect("active cell textbox");
    assert_eq!(input.role, "textbox");
    // Only the active cell mounts a text field; other visible cells are text.
    let grid_cells: Vec<&ElementInfo> = elements
        .iter()
        .filter(|element| {
            element.role == "gridcell" && element.key.as_deref().is_some_and(|key| key.starts_with("table-grid-r"))
        })
        .collect();
    assert!(grid_cells.len() >= 6, "virtual rows mount cells: {}", grid_cells.len());
    let grid_textboxes = elements
        .iter()
        .filter(|element| {
            element.role == "textbox" && element.key.as_deref().is_some_and(|key| key.starts_with("table-grid-input-"))
        })
        .count();
    assert_eq!(grid_textboxes, 1, "one active-cell textbox, not one field per cell");

    let tree = runtime.accessibility_json();
    let grid_node = a11y(&tree, TABLE_GRID_GRID).expect("grid in the a11y tree");
    assert_eq!(grid_node.get("rowCount").and_then(|value| value.as_u64()), Some(4));
    assert_eq!(grid_node.get("columnCount").and_then(|value| value.as_u64()), Some(3));
    let cell_node = a11y(&tree, &table_grid_cell_key(1, 1)).expect("cell in the a11y tree");
    assert_eq!(cell_node.get("rowIndex").and_then(|value| value.as_u64()), Some(2));
    assert_eq!(cell_node.get("columnIndex").and_then(|value| value.as_u64()), Some(2));
    assert!(a11y_states(cell_node).contains(&"selected"), "selected state: {cell_node}");
    assert_eq!(cell_node.get("current").and_then(|value| value.as_str()), Some("true"));
}
