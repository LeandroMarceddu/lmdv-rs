//! OI-250 tests: raw GFM cell extraction/serialization, the upstream
//! `EditableGrid` table editor, its app-owned journal, clipboard, write-back
//! and the headless tree proof.

use lmdv_md::Align;
use rune::{ClipboardContent, ElementInfo, Key, KeyEvent, Mods, Tx};
use rune_kit::CellCoord;
use tempfile::TempDir;

use crate::table_grid::{
    GridStructureAction, TABLE_GRID_ALIGN_CENTER, TABLE_GRID_ALIGN_LEFT, TABLE_GRID_ALIGN_NONE, TABLE_GRID_ALIGN_RIGHT,
    TABLE_GRID_CLOSE, TABLE_GRID_DELETE_COL, TABLE_GRID_DELETE_ROW, TABLE_GRID_DONE, TABLE_GRID_HSCROLL,
    TABLE_GRID_INSERT_COL_LEFT, TABLE_GRID_INSERT_COL_RIGHT, TABLE_GRID_INSERT_ROW_ABOVE, TABLE_GRID_INSERT_ROW_BELOW,
    TABLE_GRID_KEY, TABLE_GRID_MOVE_COL_LEFT, TABLE_GRID_MOVE_COL_RIGHT, TABLE_GRID_MOVE_ROW_DOWN,
    TABLE_GRID_MOVE_ROW_UP, TABLE_GRID_PANEL, TABLE_GRID_STRUCTURE, TABLE_GRID_STRUCTURE_HINT, escape_cell,
    parse_grid_source, split_row_cells,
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

fn open_in_runtime(temp: &TempDir, source: &str) -> rune::Runtime<WindowState> {
    let state = window(temp);
    let mut runtime = rune::Runtime::new(state, crate::view::view, (1280.0, 900.0), rune::Env::new(true, 2.0));
    runtime.update(|state: &mut WindowState, tx: &mut Tx| {
        let table = first_table(state, source);
        state.select_table(table);
        state.open_table_grid(tx);
    });
    runtime.frame(0.0);
    runtime
}

fn settle(runtime: &mut rune::Runtime<WindowState>) {
    for _ in 0..3 {
        runtime.frame(1.0 / 60.0);
    }
}

fn key(code: Key) -> KeyEvent {
    KeyEvent { key: code, mods: Mods::default() }
}

fn text(value: &str) -> KeyEvent {
    KeyEvent { key: Key::Text(value.to_owned()), mods: Mods::default() }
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

fn a11y_role<'a>(node: &'a serde_json::Value, role: &str) -> Option<&'a serde_json::Value> {
    if node.get("role").and_then(|value| value.as_str()) == Some(role) {
        return Some(node);
    }
    node.get("children")?.as_array()?.iter().find_map(|child| a11y_role(child, role))
}

fn a11y_states(node: &serde_json::Value) -> Vec<&str> {
    node.get("states")
        .and_then(|value| value.as_array())
        .map(|states| states.iter().filter_map(|state| state.as_str()).collect())
        .unwrap_or_default()
}

fn a11y_contains_text(node: &serde_json::Value, needle: &str) -> bool {
    for field in ["name", "label", "value", "text"] {
        if node.get(field).and_then(|value| value.as_str()).is_some_and(|text| text.contains(needle)) {
            return true;
        }
    }
    node.get("children")
        .and_then(|value| value.as_array())
        .is_some_and(|children| children.iter().any(|child| a11y_contains_text(child, needle)))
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
    let mut runtime = open_in_runtime(&temp, TABLE);
    let doc = runtime.state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");

    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        let edit = &state.tables.grid_edit;
        assert_eq!(edit.active_cell(), Some(CellCoord::new(0, 0)));
        assert_eq!(edit.editing_cell(), Some(CellCoord::new(0, 0)), "the grid opens ready to type");
        assert!(edit.editor().focused);
        assert_eq!(grid.rows.len(), 4);
        assert_eq!(grid.columns, 3);
        assert_eq!(grid.journal.len(), 0);
    }

    // Typing edits the active cell; Tab commits it and moves horizontally.
    runtime.key(text("Title"));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editor().text, "Title");
    runtime.key(key(Key::Tab));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 1)));
        assert!(!state.tables.grid_edit.is_editing(), "Tab commits and returns to navigation");
        assert_eq!(grid.rows[0][0], "Title");
        assert_eq!(grid.journal.len(), 1);
        assert_eq!(grid.journal[0].focus, (0, 0));
    }
    assert!(doc.text().text().contains("| Title | Role | Notes |"));

    // Enter begins editing; Enter commits and moves vertically.
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editing_cell(), Some(CellCoord::new(0, 1)));
    runtime.key(text("Kind"));
    settle(&mut runtime);
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 1)));
        assert_eq!(grid.rows[0][1], "Kind");
        assert_eq!(grid.journal.len(), 2);
    }

    // Shift+Tab commits and moves back to the previous cell in the linear grid.
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editing_cell(), Some(CellCoord::new(1, 1)));
    runtime.key(text("Admin"));
    settle(&mut runtime);
    runtime.key(KeyEvent { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } });
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(
            state.tables.grid_edit.active_cell(),
            Some(CellCoord::new(1, 0)),
            "Shift+Tab goes back from row 1 column 1"
        );
        assert_eq!(grid.rows[1][1], "Admin");
        assert_eq!(grid.journal.len(), 3);
    }
    assert!(doc.text().text().contains("| Alpha | Admin | a \\| b |"));

    // Ctrl+Z walks the app journal across cells, updating the document.
    runtime.key(command('z', false));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(
            state.tables.grid_edit.active_cell(),
            Some(CellCoord::new(1, 1)),
            "undo focuses the cell it restored"
        );
        assert_eq!(grid.rows[1][1], "**Owner**");
        assert_eq!(grid.journal.len(), 2);
        assert_eq!(grid.redo.len(), 1);
    }
    assert!(!doc.text().text().contains("Admin"));
    runtime.key(command('z', false));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        assert_eq!(state.table_grid().expect("grid").rows[0][1], "Role");
        assert_eq!(state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 1)));
    }
    assert!(!doc.text().text().contains("Kind"));

    // Ctrl+Shift+Z redoes coherently.
    runtime.key(command('z', true));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[0][1], "Kind");
        assert_eq!(state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 1)));
    }
    assert!(doc.text().text().contains("| Title | Kind | Notes |"));

    // Uncommitted typing is reverted first, without adding a journal step.
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editing_cell(), Some(CellCoord::new(0, 1)));
    runtime.key(text("Temporary"));
    settle(&mut runtime);
    let journal = runtime.state.table_grid().expect("grid").journal.len();
    runtime.key(command('z', false));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        assert_eq!(state.tables.grid_edit.editor().text, "Kind");
        assert_eq!(state.table_grid().expect("grid").journal.len(), journal);
        assert_eq!(state.tables.grid_edit.editing_cell(), Some(CellCoord::new(0, 1)));
    }
    assert!(!doc.text().text().contains("Temporary"));

    // Escape cancels the draft (no document write) and keeps the grid open; a
    // second Escape closes it.
    runtime.key(key(Key::Escape));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        assert!(state.table_grid().is_some(), "the grid remains open after cancelling the draft");
        assert!(!state.tables.grid_edit.is_editing());
        assert!(!state.tables.grid_edit.editor().focused);
        assert_eq!(state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 1)));
    }
    runtime.key(key(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.state.table_grid().is_none(), "a second Escape closes the grid");
}

#[test]
fn clicking_commits_activates_and_double_clicking_and_typing_edit_the_cell() {
    let temp = TempDir::new().unwrap();
    let mut runtime = open_in_runtime(&temp, TABLE);
    let cell_rect = |runtime: &rune::Runtime<WindowState>, row: usize, column: usize| {
        let key = runtime.state.tables.grid_edit.cell_key(CellCoord::new(row, column));
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("missing cell {key}"))
            .rect
    };
    // Clicking another cell while editing commits the current edit, activates
    // the clicked cell and leaves edit mode.
    runtime.update(|state: &mut WindowState, _: &mut Tx| {
        let editor = state.tables.grid_edit.editor_mut();
        editor.replace_text("Name2".to_owned());
        editor.set_caret(editor.text.len());
    });
    runtime.frame(0.0);
    let target = cell_rect(&runtime, 1, 0);
    let (x, y) = (target[0] + 12.0, target[1] + target[3] * 0.5);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 0)));
        assert_eq!(grid.rows[0][0], "Name2", "the previous cell committed");
        assert!(!state.tables.grid_edit.is_editing());
    }
    // Double-click enters edit mode and focuses that cell's textbox.
    for _ in 0..2 {
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
    }
    settle(&mut runtime);
    {
        let state = &runtime.state;
        assert_eq!(state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 0)));
        assert_eq!(state.tables.grid_edit.editing_cell(), Some(CellCoord::new(1, 0)));
        assert!(state.tables.grid_edit.editor().focused);
    }
    let focused = runtime.elements().into_iter().find(|element| element.focused).expect("focused editor");
    assert_eq!(focused.role, "textbox");
    assert_eq!(focused.label.as_deref(), Some("Row 2, column 1"));
    assert!(runtime.elements().iter().any(|element| element.key.as_deref() == Some("table-grid-editor")));

    // Typing reaches the active cell's field; Tab commits it and moves on.
    runtime.key(key(Key::End));
    settle(&mut runtime);
    runtime.key(text("X"));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editor().text, "AlphaX");
    runtime.key(key(Key::Tab));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 1)));
        assert_eq!(grid.rows[1][0], "AlphaX");
        assert_eq!(grid.journal.len(), 2);
    }
    let doc = runtime.state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
    assert!(doc.text().text().contains("| AlphaX | **Owner** | a \\| b |"));
}

#[test]
fn navigation_clamps_and_a_key_enters_edit_mode() {
    let temp = TempDir::new().unwrap();
    let mut runtime = open_in_runtime(&temp, TABLE);
    runtime.key(key(Key::Escape));
    settle(&mut runtime);
    assert!(!runtime.state.tables.grid_edit.is_editing());

    // In navigation mode arrows move the active cell without editing it.
    runtime.key(key(Key::Down));
    settle(&mut runtime);
    runtime.key(key(Key::Right));
    settle(&mut runtime);
    {
        let edit = &runtime.state.tables.grid_edit;
        assert_eq!(edit.active_cell(), Some(CellCoord::new(1, 1)));
        assert!(!edit.is_editing());
    }

    // Shift+Right extends a range for clipboard operations.
    runtime.key(KeyEvent { key: Key::Right, mods: Mods { shift: true, ..Mods::default() } });
    settle(&mut runtime);
    {
        let edit = &runtime.state.tables.grid_edit;
        assert_eq!(edit.active_cell(), Some(CellCoord::new(1, 2)));
        assert_eq!(edit.selection_range(), Some((CellCoord::new(1, 1), CellCoord::new(1, 2))));
    }

    // A plain arrow collapses the range and moves to the last row's Notes cell.
    runtime.key(key(Key::Down));
    settle(&mut runtime);
    runtime.key(key(Key::Down));
    settle(&mut runtime);
    {
        let edit = &runtime.state.tables.grid_edit;
        assert_eq!(edit.active_cell(), Some(CellCoord::new(3, 2)));
        assert_eq!(edit.selection_range(), Some((CellCoord::new(3, 2), CellCoord::new(3, 2))));
    }

    // A printable key starts editing the cell with the typed text replacing the
    // cell (upstream spreadsheet semantics); Escape cancels the draft.
    runtime.key(text("!"));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let edit = &state.tables.grid_edit;
        assert_eq!(edit.editing_cell(), Some(CellCoord::new(3, 2)));
        assert_eq!(edit.editor().text, "!");
        assert_eq!(state.table_grid().expect("grid").rows[3][2], "plain", "the draft is not committed yet");
    }
    runtime.key(key(Key::Escape));
    settle(&mut runtime);
    assert!(!runtime.state.tables.grid_edit.is_editing());
    assert_eq!(runtime.state.table_grid().expect("grid").rows[3][2], "plain");

    // Delete in navigation mode clears the selected range atomically instead of
    // entering edit mode.
    let journal = runtime.state.table_grid().expect("grid").journal.len();
    runtime.key(key(Key::Delete));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[3][2], "");
        assert_eq!(grid.journal.len(), journal + 1);
        assert!(!state.tables.grid_edit.is_editing(), "Delete clears in navigation mode");
    }
    let doc = runtime.state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
    assert!(doc.text().text().contains("| Gamma | Guest |  |"));
}

// ---- clipboard ------------------------------------------------------------

#[test]
fn pasting_tsv_fills_a_range_as_one_journal_step_and_copy_cut_use_tsv() {
    let temp = TempDir::new().unwrap();
    let board = rune::clipboard::memory();
    let mut runtime = open_in_runtime(&temp, TABLE);
    runtime.use_clipboard(&board);
    let doc = runtime.state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");

    // Cancel the opening edit and navigate to (1,1).
    runtime.key(key(Key::Escape));
    settle(&mut runtime);
    runtime.key(key(Key::Down));
    settle(&mut runtime);
    runtime.key(key(Key::Right));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 1)));

    // Paste a 2x2 TSV from the clipboard at the active cell.
    board.set_content(ClipboardContent::new("A\tB\nC\tD"));
    runtime.key(command('v', false));
    settle(&mut runtime);
    {
        let grid = runtime.state.table_grid().expect("grid");
        assert_eq!(grid.rows[1][1], "A");
        assert_eq!(grid.rows[1][2], "B");
        assert_eq!(grid.rows[2][1], "C");
        assert_eq!(grid.rows[2][2], "D");
        assert_eq!(grid.journal.len(), 1, "the whole TSV paste is one undo step");
    }
    assert!(doc.text().text().contains("| Alpha | A | B |\n| Beta | C | D |"));

    // Select the pasted 2x2 range and copy it as TSV.
    runtime.key(KeyEvent { key: Key::Right, mods: Mods { shift: true, ..Mods::default() } });
    settle(&mut runtime);
    runtime.key(KeyEvent { key: Key::Down, mods: Mods { shift: true, ..Mods::default() } });
    settle(&mut runtime);
    runtime.key(command('c', false));
    settle(&mut runtime);
    assert_eq!(board.content().expect("copied").text(), "A\tB\nC\tD");

    // Cut copies TSV and clears the range as one coherent step.
    runtime.key(command('x', false));
    settle(&mut runtime);
    assert_eq!(board.content().expect("cut").text(), "A\tB\nC\tD");
    {
        let grid = runtime.state.table_grid().expect("grid");
        assert_eq!(grid.rows[1][1], "");
        assert_eq!(grid.rows[1][2], "");
        assert_eq!(grid.rows[2][1], "");
        assert_eq!(grid.rows[2][2], "");
        assert_eq!(grid.journal.len(), 2, "cut is one coherent step");
    }
    assert!(doc.text().text().contains("| Alpha |  |  |\n| Beta |  |  |"));

    runtime.update(|state: &mut WindowState, tx: &mut Tx| {
        assert!(state.grid_undo(tx));
    });
    settle(&mut runtime);
    assert_eq!(runtime.state.table_grid().expect("grid").rows[1][1], "A");
    runtime.update(|state: &mut WindowState, tx: &mut Tx| {
        assert!(state.grid_undo(tx));
    });
    settle(&mut runtime);
    assert_eq!(runtime.state.table_grid().expect("grid").rows[1][1], "**Owner**");
    assert!(doc.text().text().contains("| Alpha | **Owner** | a \\| b |"));

    // Piping a raw Markdown pipe through a pasted cell is escaped on write-back.
    runtime.update(|state: &mut WindowState, _: &mut Tx| {
        state.tables.grid_edit.select_cell(CellCoord::new(1, 2));
    });
    settle(&mut runtime);
    board.set_content(ClipboardContent::new("x|y\tz"));
    runtime.key(command('v', false));
    settle(&mut runtime);
    assert!(doc.text().text().contains("x\\|y"));
}

#[test]
fn clipboard_handlers_are_wired_into_the_cell_textbox() {
    let temp = TempDir::new().unwrap();
    let board = rune::clipboard::memory();
    let mut runtime = open_in_runtime(&temp, TABLE);
    runtime.use_clipboard(&board);
    let doc = runtime.state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");

    // A non-empty field selection keeps normal text copy (not grid TSV).
    runtime.update(|state: &mut WindowState, _: &mut Tx| {
        state.tables.grid_edit.editor_mut().set_selection(0, 2);
    });
    settle(&mut runtime);
    runtime.key(command('c', false));
    settle(&mut runtime);
    assert_eq!(board.content().expect("field copy").text(), "Na");

    // With no field selection, Ctrl+C is intercepted and copies the active cell
    // as grid TSV.
    runtime.update(|state: &mut WindowState, _: &mut Tx| {
        let editor = state.tables.grid_edit.editor_mut();
        editor.set_caret(editor.text.len());
    });
    settle(&mut runtime);
    runtime.key(command('c', false));
    settle(&mut runtime);
    assert_eq!(board.content().expect("grid copy").text(), "Name");

    // Commit "Name2" through the textbox with Tab.
    runtime.update(|state: &mut WindowState, _: &mut Tx| {
        let editor = state.tables.grid_edit.editor_mut();
        editor.replace_text("Name2".to_owned());
        editor.set_caret(editor.text.len());
    });
    settle(&mut runtime);
    runtime.key(key(Key::Tab));
    settle(&mut runtime);
    assert_eq!(runtime.state.table_grid().expect("grid").rows[0][0], "Name2");
    assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 1)));

    // Enter begins editing (0,1); type "Kind"; Enter commits and moves down.
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editing_cell(), Some(CellCoord::new(0, 1)));
    runtime.key(text("Kind"));
    settle(&mut runtime);
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    assert_eq!(runtime.state.table_grid().expect("grid").rows[0][1], "Kind");
    assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 1)));

    // Enter begins editing (1,1) with its unchanged draft; Ctrl+Z from the
    // textbox undoes the previous journal step and reopens the restored cell.
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editing_cell(), Some(CellCoord::new(1, 1)));
    runtime.key(command('z', false));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        assert_eq!(state.table_grid().expect("grid").rows[0][1], "Role");
        assert_eq!(state.tables.grid_edit.editing_cell(), Some(CellCoord::new(0, 1)));
        assert_eq!(state.tables.grid_edit.editor().text, "Role");
    }
    assert!(!doc.text().text().contains("Kind"));

    // Ctrl+Shift+Z from the textbox redoes it.
    runtime.key(command('z', true));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        assert_eq!(state.table_grid().expect("grid").rows[0][1], "Kind");
        assert_eq!(state.tables.grid_edit.editing_cell(), Some(CellCoord::new(0, 1)));
        assert_eq!(state.tables.grid_edit.editor().text, "Kind");
    }
    assert!(doc.text().text().contains("| Name2 | Kind | Notes |"));

    // Ctrl+X from the textbox with no selection cuts the active grid cell as
    // one Clear step.
    runtime.update(|state: &mut WindowState, _: &mut Tx| {
        let editor = state.tables.grid_edit.editor_mut();
        editor.set_caret(editor.text.len());
    });
    settle(&mut runtime);
    let journal = runtime.state.table_grid().expect("grid").journal.len();
    runtime.key(command('x', false));
    settle(&mut runtime);
    {
        let state = &runtime.state;
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[0][1], "");
        assert_eq!(grid.journal.len(), journal + 1, "cut is one Clear step");
        assert!(!state.tables.grid_edit.is_editing(), "cut commits the cell and returns to navigation");
    }
    assert_eq!(board.content().expect("cut").text(), "Kind");
    assert!(doc.text().text().contains("| Name2 |  | Notes |"));
}

#[test]
fn grid_source_alignment_serializer_preserves_verbatim_and_regenerates_on_change() {
    let source = "> | A | B |\n> | :-- | --: |\n> | 1 | 2 |\n";
    let doc = lmdv_md::parse(source);
    let table = lmdv_render::table_refs(&doc).into_iter().next().expect("quoted table");
    let grid = parse_grid_source(source, &table).expect("quoted table reads");
    assert_eq!(
        grid.serialize_with_align(&grid.rows, &grid.align),
        source,
        "unchanged alignment keeps the original delimiter row, prefix and trailing newline verbatim"
    );
    assert_eq!(
        grid.serialize_with_align(&grid.rows, &[Align::Center, Align::Left]),
        "> | A | B |\n> | :---: | :--- |\n> | 1 | 2 |\n",
        "changed alignment regenerates a canonical delimiter row"
    );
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
    state.tables.grid_edit.select_cell(CellCoord::new(1, 0));
    let initial =
        state.table_grid().and_then(|grid| grid.rows.get(1)).and_then(|row| row.first()).cloned().unwrap_or_default();
    assert_eq!(initial, "Alpha");
    state.tables.grid_edit.begin_edit(CellCoord::new(1, 0), initial, None, Some("r1"), None);
    {
        let editor = state.tables.grid_edit.editor_mut();
        editor.replace_text("Alpha2".to_owned());
        editor.set_caret(editor.text.len());
        editor.focused = true;
    }
    let outcome = state.commit_active_grid_edit(&mut tx, false).expect("commit");
    assert!(outcome.edit.is_some(), "the changed cell produced an edit");
    assert_ne!(doc.revision(), before_revision);
    assert!(doc.text().text().contains("| Alpha2 | **Owner** | a \\| b |"));
    assert_eq!(state.table_grid().expect("grid").journal.len(), 1);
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
    state.tables.grid_edit.select_cell(CellCoord::new(2, 0));
    let initial =
        state.table_grid().and_then(|grid| grid.rows.get(2)).and_then(|row| row.first()).cloned().unwrap_or_default();
    assert_eq!(initial, "Beta");
    state.tables.grid_edit.begin_edit(CellCoord::new(2, 0), initial, None, Some("r2"), None);
    {
        let editor = state.tables.grid_edit.editor_mut();
        editor.replace_text("Beta2".to_owned());
        editor.set_caret(editor.text.len());
        editor.focused = true;
    }
    let outcome = state.commit_active_grid_edit(&mut tx, false).expect("commit");
    assert!(outcome.edit.is_some());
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
        let editor = state.tables.grid_edit.editor_mut();
        editor.replace_text("Blocked".to_owned());
        editor.set_caret(editor.text.len());
    }
    let _ = state.commit_active_grid_edit(&mut tx, false);
    assert_eq!(doc.text().text(), text_before, "a stale grid never overwrites the document");
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[0][0], "Name");
        assert!(grid.journal.is_empty());
    }
    assert!(state.ui.notice.as_ref().is_some_and(|notice| notice.text.contains("changed")));

    assert!(state.poll_tables(0.0, &mut tx));
    assert!(state.table_grid().is_none(), "the stale grid closes on the next poll");
}

// ---- horizontal reachability / vertical scroll ----------------------------

fn element_rect(runtime: &rune::Runtime<WindowState>, key: &str) -> [f32; 4] {
    runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"))
        .rect
}

fn assert_horizontally_visible(runtime: &rune::Runtime<WindowState>, key: &str) {
    let viewport = element_rect(runtime, TABLE_GRID_HSCROLL);
    let rect = element_rect(runtime, key);
    assert!(
        rect[0] >= viewport[0] - 0.5,
        "{key} starts off the left of {TABLE_GRID_HSCROLL}: cell {rect:?}, viewport {viewport:?}"
    );
    assert!(
        rect[0] + rect[2] <= viewport[0] + viewport[2] + 0.5,
        "{key} starts off the right of {TABLE_GRID_HSCROLL}: cell {rect:?}, viewport {viewport:?}"
    );
}

#[test]
fn a_wide_unbreakable_grid_scrolls_horizontally_to_reach_the_far_column() {
    let token = "x".repeat(200);
    let source = format!("# Wide\n\n| A | B |\n| --- | --- |\n| {token} | far |\n");
    let temp = TempDir::new().unwrap();
    let mut runtime = open_in_runtime(&temp, &source);
    let far_key = runtime.state.tables.grid_edit.cell_key(CellCoord::new(0, 1));
    let (max_x, _) = runtime.scroll_max_f64(TABLE_GRID_HSCROLL).expect("horizontal scroller max");
    assert!(max_x > 0.0, "the planned columns overflow the panel: max_x={max_x}");
    assert_eq!(runtime.scroll_offset_f64(TABLE_GRID_HSCROLL), Some((0.0, 0.0)));
    let viewport = element_rect(&runtime, TABLE_GRID_HSCROLL);
    let initial = element_rect(&runtime, &far_key);
    assert!(
        initial[0] >= viewport[0] + viewport[2],
        "the far column starts off-screen: cell {initial:?}, viewport {viewport:?}"
    );

    // Arrow navigation brings the off-screen cell into the horizontal viewport.
    runtime.key(key(Key::Escape));
    settle(&mut runtime);
    runtime.key(key(Key::Right));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 1)));
    let (offset_x, _) = runtime.scroll_offset_f64(TABLE_GRID_HSCROLL).expect("horizontal offset");
    assert!(offset_x > 0.0, "navigating right scrolls the horizontal scroller: offset_x={offset_x}");
    assert_horizontally_visible(&runtime, &far_key);

    // Left returns to the first column and back to the left edge.
    runtime.key(key(Key::Left));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 0)));
    assert_eq!(runtime.scroll_offset_f64(TABLE_GRID_HSCROLL), Some((0.0, 0.0)));

    // The custom inline editor's Tab commits and moves into the far column, scrolling it in.
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    runtime.key(text("A2"));
    settle(&mut runtime);
    runtime.key(key(Key::Tab));
    settle(&mut runtime);
    assert_eq!(runtime.state.table_grid().expect("grid").rows[0][0], "A2");
    assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 1)));
    let (offset_x, _) = runtime.scroll_offset_f64(TABLE_GRID_HSCROLL).expect("horizontal offset");
    assert!(offset_x > 0.0, "Tab from the editor scrolls the far column in: offset_x={offset_x}");
    assert_horizontally_visible(&runtime, &far_key);

    // Entering edit mode on the far cell keeps the custom editor inside the viewport.
    runtime.key(key(Key::Enter));
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editing_cell(), Some(CellCoord::new(0, 1)));
    let editor_key = runtime.state.tables.grid_edit.editor_key();
    assert_horizontally_visible(&runtime, &editor_key);
    runtime.key(key(Key::Escape));
    settle(&mut runtime);
    assert!(!runtime.state.tables.grid_edit.is_editing());

    // Double-clicking the far cell enters its editor at the scrolled position.
    let target = element_rect(&runtime, &far_key);
    let (x, y) = (target[0] + target[2] * 0.5, target[1] + target[3] * 0.5);
    for _ in 0..2 {
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
    }
    settle(&mut runtime);
    assert_eq!(runtime.state.tables.grid_edit.editing_cell(), Some(CellCoord::new(0, 1)));
    let editor_key = runtime.state.tables.grid_edit.editor_key();
    assert_horizontally_visible(&runtime, &editor_key);
}

#[test]
fn a_tall_grid_keeps_its_vertical_scroll_inside_the_horizontal_wrapper() {
    let mut source = String::from("# Tall\n\n| Name | Role |\n| --- | --- |\n");
    for row in 0..80 {
        source.push_str(&format!("| Row {row} | Value {row} |\n"));
    }
    let temp = TempDir::new().unwrap();
    let mut runtime = open_in_runtime(&temp, &source);
    runtime.key(key(Key::Escape));
    settle(&mut runtime);
    let viewport_key = "table-grid-viewport";
    let (_, max_y) = runtime.scroll_max_f64(viewport_key).expect("vertical scroller max");
    assert!(max_y > 0.0, "eighty rows overflow the panel: max_y={max_y}");
    let grid = element_rect(&runtime, TABLE_GRID_KEY);
    let (x, y) = (grid[0] + grid[2] * 0.5, grid[1] + 40.0);
    runtime.wheel(x, y, -600.0);
    for _ in 0..60 {
        runtime.frame(1.0 / 60.0);
    }
    let (_, offset_y) = runtime.scroll_offset_f64(viewport_key).expect("vertical offset");
    assert!(offset_y > 0.0, "wheel over the grid scrolls its rows: offset_y={offset_y}");
    assert_eq!(
        runtime.scroll_offset_f64(TABLE_GRID_HSCROLL),
        Some((0.0, 0.0)),
        "the outer horizontal wrapper never takes the vertical wheel"
    );
}

// ---- headless scene / tree proof ------------------------------------------

#[test]
fn the_scene_draws_grid_roles_indices_and_the_edited_cell_committed_back() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    crate::table_ui::scene_table_grid(&mut state);
    assert_eq!(crate::SCENES.iter().filter(|(name, _)| *name == "table-grid").count(), 1);
    {
        let grid = state.table_grid().expect("grid");
        assert_eq!(grid.rows[1][1], "**Edited**");
        let edit = &state.tables.grid_edit;
        assert_eq!(edit.active_cell(), Some(CellCoord::new(1, 1)));
        assert_eq!(edit.editing_cell(), Some(CellCoord::new(1, 1)));
        assert_eq!(edit.editor().text, "**Edited**");
        assert!(edit.editor().focused);
    }
    {
        let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
        assert!(doc.text().text().contains("| Alpha | **Edited** | a \\| b |"), "edited cell is in the document");
    }
    let keys = {
        let edit = &state.tables.grid_edit;
        (
            edit.row_key("r0"),
            edit.row_key("r1"),
            edit.cell_key(CellCoord::new(0, 0)),
            edit.cell_key(CellCoord::new(1, 1)),
            edit.editor_key(),
        )
    };

    let mut runtime = rune::Runtime::new(state, crate::view::view, (1280.0, 900.0), rune::Env::new(true, 2.0));
    runtime.frame(0.0);
    let elements = runtime.elements();
    let element_keys: Vec<&str> = elements.iter().filter_map(|element| element.key.as_deref()).collect();
    for key in [
        TABLE_GRID_KEY,
        TABLE_GRID_PANEL,
        TABLE_GRID_DONE,
        TABLE_GRID_CLOSE,
        keys.0.as_str(),
        keys.1.as_str(),
        keys.2.as_str(),
        keys.3.as_str(),
        keys.4.as_str(),
    ] {
        assert!(element_keys.contains(&key), "missing {key}: {element_keys:?}");
    }
    assert!(
        element_keys.iter().any(|key| key.starts_with("table-edit-")),
        "the table bar keeps its Edit table entry point"
    );
    let grid = elements.iter().find(|element| element.key.as_deref() == Some(TABLE_GRID_KEY)).expect("grid");
    assert_eq!(grid.role, "grid");
    let row = elements.iter().find(|element| element.key.as_deref() == Some(keys.1.as_str())).expect("row");
    assert_eq!(row.role, "row");
    let cell = elements.iter().find(|element| element.key.as_deref() == Some(keys.3.as_str())).expect("edited cell");
    assert_eq!(cell.role, "gridcell");
    assert!(cell.item_selected, "the active cell is selected");
    let grid_cells: Vec<&ElementInfo> = elements
        .iter()
        .filter(|element| {
            element.role == "gridcell" && element.key.as_deref().is_some_and(|key| key.starts_with("table-grid-cell-"))
        })
        .collect();
    assert!(grid_cells.len() >= 6, "virtual rows mount cells: {}", grid_cells.len());
    // Only the active cell mounts a text field; other visible cells are text.
    let grid_textboxes: Vec<&ElementInfo> = elements
        .iter()
        .filter(|element| element.role == "textbox" && element.label.as_deref() == Some("Row 2, column 2"))
        .collect();
    assert_eq!(grid_textboxes.len(), 1, "one active-cell textbox, not one field per cell");
    let focused = elements.iter().find(|element| element.focused).map(|element| element.role);
    assert_eq!(focused, Some("textbox"));

    let tree = crate::test_support::a11y_json(&runtime);
    let grid_node = a11y_role(&tree, "grid").expect("grid in the a11y tree");
    assert_eq!(grid_node.get("rowCount").and_then(|value| value.as_u64()), Some(4));
    assert_eq!(grid_node.get("columnCount").and_then(|value| value.as_u64()), Some(3));
    assert_eq!(grid_node.get("activeDescendant").and_then(|value| value.as_str()), Some(keys.3.as_str()));
    let row_node = a11y(&tree, &keys.1).expect("row in the a11y tree");
    assert_eq!(row_node.get("rowIndex").and_then(|value| value.as_u64()), Some(2));
    let cell_node = a11y(&tree, &keys.3).expect("cell in the a11y tree");
    assert_eq!(cell_node.get("columnIndex").and_then(|value| value.as_u64()), Some(2));
    assert!(a11y_states(cell_node).contains(&"selected"), "selected state: {cell_node}");
    assert!(a11y_contains_text(cell_node, "**Edited**"), "committed cell text in the tree: {cell_node}");
}

// ---- structural editing toolbar (OI-250) ----------------------------------

fn click_key(runtime: &mut rune::Runtime<WindowState>, key: &str) {
    let target = element_rect(runtime, key);
    let (x, y) = (target[0] + target[2] * 0.5, target[1] + target[3] * 0.5);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn select_grid_cell(runtime: &mut rune::Runtime<WindowState>, coord: CellCoord) {
    runtime.update(|state: &mut WindowState, _: &mut Tx| {
        if state.tables.grid_edit.is_editing() {
            state.tables.grid_edit.cancel_edit(false, None);
        }
        state.tables.grid_edit.select_cell(coord);
    });
    settle(runtime);
}

fn grid_doc_text(runtime: &rune::Runtime<WindowState>) -> String {
    runtime
        .state
        .active_tab()
        .and_then(|tab| tab.document())
        .map(|document| document.text().text().to_owned())
        .expect("document")
}

fn parsed_grid_align(runtime: &rune::Runtime<WindowState>) -> Vec<Align> {
    let text = grid_doc_text(runtime);
    let doc = lmdv_md::parse(&text);
    lmdv_render::table_refs(&doc).into_iter().next().expect("drawn table").align
}

#[test]
fn the_grid_toolbar_exposes_every_structure_action_with_labels_help_and_disabled_states() {
    let temp = TempDir::new().unwrap();
    lmdv_i18n::with_locale("en", || {
        let mut runtime = open_in_runtime(&temp, TABLE);
        runtime.frame(0.0);
        let hint = lmdv_i18n::t!("table.structureHint");
        let elements = runtime.elements();
        let toolbar =
            elements.iter().find(|element| element.key.as_deref() == Some(TABLE_GRID_STRUCTURE)).expect("toolbar");
        assert_eq!(toolbar.role, "toolbar");
        assert_eq!(toolbar.label.as_deref(), Some(hint));
        let hint_el = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(TABLE_GRID_STRUCTURE_HINT))
            .expect("structure hint text");
        assert_eq!(hint_el.text.as_deref(), Some(hint));

        let expected = [
            (GridStructureAction::InsertRowAbove, TABLE_GRID_INSERT_ROW_ABOVE, "Insert row above", false),
            (GridStructureAction::InsertRowBelow, TABLE_GRID_INSERT_ROW_BELOW, "Insert row below", false),
            (GridStructureAction::DeleteRow, TABLE_GRID_DELETE_ROW, "Delete row", false),
            (GridStructureAction::InsertColumnLeft, TABLE_GRID_INSERT_COL_LEFT, "Insert column left", false),
            (GridStructureAction::InsertColumnRight, TABLE_GRID_INSERT_COL_RIGHT, "Insert column right", false),
            (GridStructureAction::DeleteColumn, TABLE_GRID_DELETE_COL, "Delete column", false),
            (GridStructureAction::MoveRowUp, TABLE_GRID_MOVE_ROW_UP, "Move row up", true),
            (GridStructureAction::MoveRowDown, TABLE_GRID_MOVE_ROW_DOWN, "Move row down", true),
            (GridStructureAction::MoveColumnLeft, TABLE_GRID_MOVE_COL_LEFT, "Move column left", true),
            (GridStructureAction::MoveColumnRight, TABLE_GRID_MOVE_COL_RIGHT, "Move column right", false),
            (GridStructureAction::AlignLeft, TABLE_GRID_ALIGN_LEFT, "Align left", false),
            (GridStructureAction::AlignCenter, TABLE_GRID_ALIGN_CENTER, "Align center", false),
            (GridStructureAction::AlignRight, TABLE_GRID_ALIGN_RIGHT, "Align right", false),
            (GridStructureAction::AlignNone, TABLE_GRID_ALIGN_NONE, "No alignment", false),
        ];
        assert_eq!(expected.len(), GridStructureAction::ALL.len());
        for (index, action) in GridStructureAction::ALL.into_iter().enumerate() {
            let (expected_action, key, label, disabled) = expected[index];
            assert_eq!(action, expected_action);
            assert_eq!(action.element_key(), key, "stable key for {label}");
            let button = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing toolbar button {key}"));
            assert_eq!(button.role, "button", "{key}");
            assert!(button.focusable, "{key} must stay keyboard-focusable");
            assert_eq!(button.label.as_deref(), Some(label), "{key} accessible label");
            assert_eq!(button.disabled, disabled, "{key} disabled at the header cell (0,0)");
        }

        let tree = crate::test_support::a11y_json(&runtime);
        let toolbar_node = a11y(&tree, TABLE_GRID_STRUCTURE).expect("toolbar in a11y tree");
        assert_eq!(toolbar_node.get("role").and_then(|value| value.as_str()), Some("toolbar"));
        assert_eq!(toolbar_node.get("description").and_then(|value| value.as_str()), Some(hint));
        for (_, key, label, disabled) in expected {
            let node = a11y(&tree, key).unwrap_or_else(|| panic!("missing a11y node {key}"));
            assert_eq!(node.get("name").and_then(|value| value.as_str()), Some(label), "{key} ARIA label");
            assert_eq!(node.get("description").and_then(|value| value.as_str()), Some(label), "{key} help");
            assert_eq!(a11y_states(node).contains(&"disabled"), disabled, "{key} ARIA disabled state");
        }

        // At the last row/column the remaining move actions disable in the
        // other direction while deletes stay available (more than one row/col).
        select_grid_cell(&mut runtime, CellCoord::new(3, 2));
        let elements = runtime.elements();
        let button = |elements: &[ElementInfo], key: &str| {
            elements.iter().find(|element| element.key.as_deref() == Some(key)).expect("button").disabled
        };
        assert!(!button(&elements, TABLE_GRID_MOVE_ROW_UP), "last row can move up");
        assert!(button(&elements, TABLE_GRID_MOVE_ROW_DOWN), "last row cannot move down");
        assert!(!button(&elements, TABLE_GRID_MOVE_COL_LEFT), "last column can move left");
        assert!(button(&elements, TABLE_GRID_MOVE_COL_RIGHT), "last column cannot move right");
        assert!(!button(&elements, TABLE_GRID_DELETE_ROW));
        assert!(!button(&elements, TABLE_GRID_DELETE_COL));

        // Row 1 is the first body row: it cannot move up into the header.
        select_grid_cell(&mut runtime, CellCoord::new(1, 1));
        let elements = runtime.elements();
        assert!(button(&elements, TABLE_GRID_MOVE_ROW_UP), "first body row cannot cross the header");
        assert!(!button(&elements, TABLE_GRID_MOVE_ROW_DOWN), "first body row can move down");
        assert!(!button(&elements, TABLE_GRID_MOVE_COL_LEFT), "middle column can move left");
        assert!(!button(&elements, TABLE_GRID_MOVE_COL_RIGHT), "middle column can move right");

        // Without an active cell every action is disabled and still focusable.
        runtime.update(|state: &mut WindowState, _: &mut Tx| {
            state.tables.grid_edit.table_mut().cells_mut().clear();
        });
        settle(&mut runtime);
        let elements = runtime.elements();
        for action in GridStructureAction::ALL {
            let element = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(action.element_key()))
                .unwrap_or_else(|| panic!("missing {}", action.element_key()));
            assert!(element.disabled, "{} is disabled with no active cell", action.element_key());
            assert!(element.focusable, "{} stays focusable with no active cell", action.element_key());
        }
    });
}

#[test]
fn clicking_row_structure_actions_through_the_runtime_updates_the_grid_and_document() {
    let temp = TempDir::new().unwrap();
    lmdv_i18n::with_locale("en", || {
        let mut runtime = open_in_runtime(&temp, TABLE);
        select_grid_cell(&mut runtime, CellCoord::new(1, 1));

        click_key(&mut runtime, TABLE_GRID_INSERT_ROW_ABOVE);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows.len(), 5);
            assert_eq!(grid.rows[1], vec![String::new(), String::new(), String::new()], "new blank row");
            assert_eq!(grid.rows[2][0], "Alpha", "old active row moved down");
            assert_eq!(grid.align, [Align::Left, Align::Center, Align::Right], "row edits keep alignments");
            assert_eq!(grid.journal.len(), 1);
            assert_eq!(grid.journal[0].before.as_ref().map(|shape| shape.rows.len()), Some(4));
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 1)));
        }
        assert!(
            grid_doc_text(&runtime).contains(
                "| Name | Role | Notes |\n| :--- | :---: | ---: |\n|  |  |  |\n| Alpha | **Owner** | a \\| b |"
            )
        );

        click_key(&mut runtime, TABLE_GRID_INSERT_ROW_BELOW);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows.len(), 6);
            assert_eq!(grid.rows[2], vec![String::new(), String::new(), String::new()], "row inserted below");
            assert_eq!(grid.rows[3][0], "Alpha");
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(2, 1)));
            assert_eq!(grid.journal.len(), 2);
        }

        click_key(&mut runtime, TABLE_GRID_DELETE_ROW);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows.len(), 5, "deleting the inserted row removes it");
            assert_eq!(grid.rows[2][0], "Alpha");
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(2, 1)));
            assert_eq!(grid.journal.len(), 3);
        }

        select_grid_cell(&mut runtime, CellCoord::new(1, 1));
        click_key(&mut runtime, TABLE_GRID_MOVE_ROW_DOWN);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows[1][0], "Alpha", "the first inserted row moved down");
            assert!(grid.rows[2].iter().all(String::is_empty), "the blank row moved down");
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(2, 1)));
            assert_eq!(grid.journal.len(), 4);
        }
        click_key(&mut runtime, TABLE_GRID_MOVE_ROW_UP);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert!(grid.rows[1].iter().all(String::is_empty));
            assert_eq!(grid.rows[2][0], "Alpha");
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 1)));
            assert_eq!(grid.journal.len(), 5);
            assert_eq!(grid.widths.len(), 3);
        }
    });
}

#[test]
fn clicking_column_structure_actions_through_the_runtime_reflows_widths_and_alignments() {
    let temp = TempDir::new().unwrap();
    lmdv_i18n::with_locale("en", || {
        let mut runtime = open_in_runtime(&temp, TABLE);
        select_grid_cell(&mut runtime, CellCoord::new(1, 1));

        click_key(&mut runtime, TABLE_GRID_INSERT_COL_LEFT);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.columns, 4);
            assert_eq!(grid.align, [Align::Left, Align::None, Align::Center, Align::Right]);
            assert!(grid.rows.iter().all(|row| row.len() == 4), "every row widens to the new column count");
            assert_eq!(grid.rows[0], vec!["Name".to_owned(), String::new(), "Role".to_owned(), "Notes".to_owned()]);
            assert_eq!(grid.widths.len(), 4, "column widths are replanned");
            assert_eq!(grid.natural.len(), 4);
            assert_eq!(grid.minimum.len(), 4);
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 1)));
            assert_eq!(grid.journal.len(), 1);
        }
        assert!(
            grid_doc_text(&runtime).contains(
                "| Name |  | Role | Notes |\n| :--- | --- | :---: | ---: |\n| Alpha |  | **Owner** | a \\| b |"
            )
        );

        click_key(&mut runtime, TABLE_GRID_INSERT_COL_RIGHT);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.columns, 5);
            assert_eq!(grid.align, [Align::Left, Align::None, Align::None, Align::Center, Align::Right]);
            assert_eq!(grid.rows[0][3], "Role");
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 2)));
            assert_eq!(grid.journal.len(), 2);
        }
        assert!(grid_doc_text(&runtime).contains("| Name |  |  | Role | Notes |"));
        assert!(grid_doc_text(&runtime).contains("| :--- | --- | --- | :---: | ---: |"));

        click_key(&mut runtime, TABLE_GRID_DELETE_COL);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.columns, 4);
            assert_eq!(grid.align, [Align::Left, Align::None, Align::Center, Align::Right]);
            assert_eq!(grid.rows[0], vec!["Name", "", "Role", "Notes"]);
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 2)));
            assert_eq!(grid.widths.len(), 4, "widths replanned after deletion");
            assert_eq!(grid.journal.len(), 3);
        }

        click_key(&mut runtime, TABLE_GRID_MOVE_COL_LEFT);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows[0], vec!["Name", "Role", "", "Notes"]);
            assert_eq!(grid.align, [Align::Left, Align::Center, Align::None, Align::Right]);
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 1)));
            assert_eq!(grid.journal.len(), 4);
        }
        assert!(grid_doc_text(&runtime).contains("| Name | Role |  | Notes |"));
        assert!(grid_doc_text(&runtime).contains("| :--- | :---: | --- | ---: |"));

        click_key(&mut runtime, TABLE_GRID_MOVE_COL_RIGHT);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows[0], vec!["Name", "", "Role", "Notes"]);
            assert_eq!(grid.align, [Align::Left, Align::None, Align::Center, Align::Right]);
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 2)));
            assert_eq!(grid.journal.len(), 5);
        }
    });
}

#[test]
fn clicking_alignment_actions_regenerates_the_delimiter_and_reparses_alignment() {
    let temp = TempDir::new().unwrap();
    lmdv_i18n::with_locale("en", || {
        let mut runtime = open_in_runtime(&temp, TABLE);
        let rows_before = runtime.state.table_grid().expect("grid").rows.clone();
        select_grid_cell(&mut runtime, CellCoord::new(1, 0));

        click_key(&mut runtime, TABLE_GRID_ALIGN_CENTER);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.align, [Align::Center, Align::Center, Align::Right]);
            assert_eq!(grid.rows, rows_before, "alignment never changes cell text");
            assert_eq!(grid.journal.len(), 1);
            assert!(grid.is_dirty(), "an alignment change is a dirty table edit");
        }
        assert!(grid_doc_text(&runtime).contains("| :---: | :---: | ---: |"));
        assert_eq!(parsed_grid_align(&runtime), [Align::Center, Align::Center, Align::Right]);

        select_grid_cell(&mut runtime, CellCoord::new(1, 1));
        click_key(&mut runtime, TABLE_GRID_ALIGN_RIGHT);
        assert!(grid_doc_text(&runtime).contains("| :---: | ---: | ---: |"));
        assert_eq!(parsed_grid_align(&runtime), [Align::Center, Align::Right, Align::Right]);

        select_grid_cell(&mut runtime, CellCoord::new(1, 2));
        click_key(&mut runtime, TABLE_GRID_ALIGN_NONE);
        assert!(grid_doc_text(&runtime).contains("| :---: | ---: | --- |"));
        assert_eq!(parsed_grid_align(&runtime), [Align::Center, Align::Right, Align::None]);

        select_grid_cell(&mut runtime, CellCoord::new(1, 0));
        click_key(&mut runtime, TABLE_GRID_ALIGN_LEFT);
        assert!(grid_doc_text(&runtime).contains("| :--- | ---: | --- |"));
        assert_eq!(parsed_grid_align(&runtime), [Align::Left, Align::Right, Align::None]);
        assert_eq!(runtime.state.table_grid().expect("grid").journal.len(), 4);

        // Clicking the alignment the column already has is a handled no-op: no
        // document write and no journal step.
        let revision = runtime.state.active_tab().and_then(|tab| tab.document()).map(|doc| doc.revision());
        click_key(&mut runtime, TABLE_GRID_ALIGN_LEFT);
        assert_eq!(runtime.state.table_grid().expect("grid").journal.len(), 4);
        assert_eq!(runtime.state.active_tab().and_then(|tab| tab.document()).map(|doc| doc.revision()), revision);
        assert_eq!(parsed_grid_align(&runtime), [Align::Left, Align::Right, Align::None]);
    });
}

#[test]
fn header_row_actions_preserve_the_gfm_header_invariant() {
    let temp = TempDir::new().unwrap();
    lmdv_i18n::with_locale("en", || {
        let mut runtime = open_in_runtime(&temp, TABLE);
        let original_doc = grid_doc_text(&runtime);
        select_grid_cell(&mut runtime, CellCoord::new(0, 0));

        click_key(&mut runtime, TABLE_GRID_INSERT_ROW_ABOVE);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows.len(), 5);
            assert!(grid.rows[0].iter().all(String::is_empty), "row 0 is the newly inserted header");
            assert_eq!(grid.rows[1][0], "Name", "the old header becomes the first body row");
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 0)));
            assert_eq!(grid.journal.len(), 1);
        }
        assert!(
            grid_doc_text(&runtime).contains(
                "|  |  |  |\n| :--- | :---: | ---: |\n| Name | Role | Notes |\n| Alpha | **Owner** | a \\| b |"
            )
        );

        runtime.key(command('z', false));
        settle(&mut runtime);
        assert_eq!(grid_doc_text(&runtime), original_doc, "undo restores the original header");
        assert!(!runtime.state.table_grid().expect("grid").is_dirty());

        select_grid_cell(&mut runtime, CellCoord::new(0, 0));
        click_key(&mut runtime, TABLE_GRID_DELETE_ROW);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows.len(), 3);
            assert_eq!(grid.rows[0][0], "Alpha", "deleting the header promotes the first body row");
            assert_eq!(grid.rows[1][0], "Beta");
            assert_eq!(grid.align, [Align::Left, Align::Center, Align::Right], "alignment survives header deletion");
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 0)));
            assert_eq!(grid.journal.len(), 1, "undo removed the insert step before deleting the header");
        }
        assert!(
            grid_doc_text(&runtime).contains(
                "| Alpha | **Owner** | a \\| b |\n| :--- | :---: | ---: |\n| Beta | Member | `code \\| pipe` |"
            )
        );

        runtime.key(command('z', false));
        settle(&mut runtime);
        assert_eq!(grid_doc_text(&runtime), original_doc, "undo restores the deleted header");
        assert_eq!(runtime.state.table_grid().expect("grid").rows[0][0], "Name");
    });
}

#[test]
fn deleting_the_last_row_or_column_is_disabled_and_refused() {
    let temp = TempDir::new().unwrap();
    let single_column = "| Only |\n| :---: |\n| One |\n| Two |\n";
    lmdv_i18n::with_locale("en", || {
        let mut runtime = open_in_runtime(&temp, single_column);
        select_grid_cell(&mut runtime, CellCoord::new(1, 0));
        let elements = runtime.elements();
        let disabled = |elements: &[ElementInfo], key: &str| {
            elements.iter().find(|element| element.key.as_deref() == Some(key)).expect("button").disabled
        };
        assert!(disabled(&elements, TABLE_GRID_DELETE_COL), "the only column cannot be deleted");
        assert!(!disabled(&elements, TABLE_GRID_DELETE_ROW), "a body row can still be deleted");

        click_key(&mut runtime, TABLE_GRID_DELETE_ROW);
        assert_eq!(runtime.state.table_grid().expect("grid").rows.len(), 2);
        click_key(&mut runtime, TABLE_GRID_DELETE_ROW);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows.len(), 1, "only the header row remains");
            assert_eq!(grid.rows[0][0], "Only");
            assert_eq!(grid.journal.len(), 2);
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(0, 0)));
        }
        settle(&mut runtime);
        let elements = runtime.elements();
        assert!(disabled(&elements, TABLE_GRID_DELETE_ROW), "the last remaining row cannot be deleted");
        assert!(disabled(&elements, TABLE_GRID_DELETE_COL), "the last remaining column cannot be deleted");
        let delete_row =
            elements.iter().find(|element| element.key.as_deref() == Some(TABLE_GRID_DELETE_ROW)).expect("delete row");
        assert!(delete_row.focusable, "disabled toolbar buttons stay focusable");

        let doc_before = grid_doc_text(&runtime);
        runtime.update(|state: &mut WindowState, tx: &mut Tx| {
            assert!(!state.apply_grid_structure(GridStructureAction::DeleteRow, tx));
            assert!(!state.apply_grid_structure(GridStructureAction::DeleteColumn, tx));
        });
        assert_eq!(grid_doc_text(&runtime), doc_before, "refused actions never write the document");
        assert_eq!(runtime.state.table_grid().expect("grid").journal.len(), 2, "refused actions add no step");
    });
}

#[test]
fn undo_redo_restores_rows_alignments_and_delimiters_as_single_steps() {
    let temp = TempDir::new().unwrap();
    lmdv_i18n::with_locale("en", || {
        let mut runtime = open_in_runtime(&temp, TABLE);
        select_grid_cell(&mut runtime, CellCoord::new(1, 0));

        click_key(&mut runtime, TABLE_GRID_ALIGN_RIGHT);
        assert_eq!(runtime.state.table_grid().expect("grid").align, [Align::Right, Align::Center, Align::Right]);
        assert!(grid_doc_text(&runtime).contains("| ---: | :---: | ---: |"));
        assert_eq!(runtime.state.table_grid().expect("grid").journal.len(), 1);

        click_key(&mut runtime, TABLE_GRID_INSERT_COL_RIGHT);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.columns, 4);
            assert_eq!(grid.align, [Align::Right, Align::None, Align::Center, Align::Right]);
            assert_eq!(grid.journal.len(), 2);
        }
        assert!(grid_doc_text(&runtime).contains("| Name |  | Role | Notes |"));
        assert!(grid_doc_text(&runtime).contains("| ---: | --- | :---: | ---: |"));
        assert_eq!(parsed_grid_align(&runtime), [Align::Right, Align::None, Align::Center, Align::Right]);

        // Undo the column insertion (step 2): rows, alignment and delimiter
        // return together and the alignment step remains.
        runtime.key(command('z', false));
        settle(&mut runtime);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.columns, 3);
            assert!(grid.rows.iter().all(|row| row.len() == 3));
            assert_eq!(grid.rows[0], vec!["Name", "Role", "Notes"]);
            assert_eq!(grid.align, [Align::Right, Align::Center, Align::Right]);
            assert_eq!(grid.delimiter, "| ---: | :---: | ---: |");
            assert_eq!(grid.journal.len(), 1);
            assert_eq!(grid.redo.len(), 1);
            assert_eq!(grid.widths.len(), 3);
        }
        assert_eq!(parsed_grid_align(&runtime), [Align::Right, Align::Center, Align::Right]);

        // Undo the alignment step (step 1): the original delimiter and align
        // return, and the table is clean again.
        runtime.key(command('z', false));
        settle(&mut runtime);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.align, [Align::Left, Align::Center, Align::Right]);
            assert_eq!(grid.delimiter, "| :--- | :---: | ---: |");
            assert_eq!(grid.journal.len(), 0);
            assert_eq!(grid.redo.len(), 2);
            assert!(!grid.is_dirty());
        }
        assert_eq!(parsed_grid_align(&runtime), [Align::Left, Align::Center, Align::Right]);
        assert!(grid_doc_text(&runtime).contains("| Name | Role | Notes |\n| :--- | :---: | ---: |"));

        // Redo both in order: alignment first, then the inserted column.
        runtime.key(command('z', true));
        settle(&mut runtime);
        assert_eq!(runtime.state.table_grid().expect("grid").align, [Align::Right, Align::Center, Align::Right]);
        assert!(grid_doc_text(&runtime).contains("| ---: | :---: | ---: |"));
        runtime.key(command('z', true));
        settle(&mut runtime);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.columns, 4);
            assert_eq!(grid.align, [Align::Right, Align::None, Align::Center, Align::Right]);
            assert_eq!(grid.rows[0], vec!["Name", "", "Role", "Notes"]);
            assert_eq!(grid.journal.len(), 2);
            assert_eq!(grid.redo.len(), 0);
            assert!(grid.is_dirty());
        }
        assert!(grid_doc_text(&runtime).contains("| ---: | --- | :---: | ---: |"));
    });
}

#[test]
fn structure_actions_commit_an_open_draft_then_clamp_selection_and_replan() {
    let temp = TempDir::new().unwrap();
    lmdv_i18n::with_locale("en", || {
        let mut runtime = open_in_runtime(&temp, TABLE);
        // The grid opens editing (0,0) with "Name". Type a draft and click a
        // structure action without committing it first.
        runtime.update(|state: &mut WindowState, _: &mut Tx| {
            let editor = state.tables.grid_edit.editor_mut();
            editor.replace_text("Title".to_owned());
            editor.set_caret(editor.text.len());
            editor.focused = true;
        });
        settle(&mut runtime);
        click_key(&mut runtime, TABLE_GRID_INSERT_ROW_BELOW);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows[0][0], "Title", "the open draft was committed by the structure action");
            assert_eq!(grid.rows.len(), 5);
            assert_eq!(grid.rows[1], vec![String::new(), String::new(), String::new()]);
            assert_eq!(grid.journal.len(), 2, "draft commit and structural change are separate single steps");
            assert!(grid.journal[0].before.is_none(), "the draft is a cell change step");
            assert!(grid.journal[1].before.is_some(), "the row insertion is one shape step");
            assert!(!runtime.state.tables.grid_edit.is_editing());
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(1, 0)));
        }
        assert!(grid_doc_text(&runtime).contains(
            "| Title | Role | Notes |\n| :--- | :---: | ---: |\n|  |  |  |\n| Alpha | **Owner** | a \\| b |"
        ));

        runtime.key(command('z', false));
        settle(&mut runtime);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows.len(), 4, "first undo removes only the inserted row");
            assert_eq!(grid.rows[0][0], "Title");
            assert_eq!(grid.journal.len(), 1);
        }
        runtime.key(command('z', false));
        settle(&mut runtime);
        assert_eq!(runtime.state.table_grid().expect("grid").rows[0][0], "Name");
        assert_eq!(runtime.state.table_grid().expect("grid").journal.len(), 0);

        // Undo/redo of the draft + structure pair returns to the inserted row.
        runtime.key(command('z', true));
        settle(&mut runtime);
        runtime.key(command('z', true));
        settle(&mut runtime);
        assert_eq!(runtime.state.table_grid().expect("grid").rows.len(), 5);
        assert_eq!(runtime.state.table_grid().expect("grid").rows[0][0], "Title");

        // Selection clamping: a 2D range reaching the last row/column shrinks
        // into the new bounds after deleting the active last column and row.
        select_grid_cell(&mut runtime, CellCoord::new(3, 2));
        runtime.update(|state: &mut WindowState, _: &mut Tx| {
            state.tables.grid_edit.select_cell(CellCoord::new(2, 1));
            state.tables.grid_edit.table_mut().cells_mut().extend_to(CellCoord::new(3, 2));
        });
        settle(&mut runtime);
        click_key(&mut runtime, TABLE_GRID_DELETE_COL);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.columns, 2);
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(3, 1)));
            assert_eq!(
                runtime.state.tables.grid_edit.selection_range(),
                Some((CellCoord::new(2, 1), CellCoord::new(3, 1))),
                "the selected range clamps to the new column count"
            );
            assert_eq!(grid.widths.len(), 2);
        }
        click_key(&mut runtime, TABLE_GRID_DELETE_ROW);
        {
            let grid = runtime.state.table_grid().expect("grid");
            assert_eq!(grid.rows.len(), 4);
            assert_eq!(runtime.state.tables.grid_edit.active_cell(), Some(CellCoord::new(3, 1)));
        }
    });
}

#[test]
fn structure_writes_preserve_quote_prefix_and_trailing_newline_choice() {
    let temp = TempDir::new().unwrap();
    let quoted = "> | A | B |\n> | --- | ---: |\n> | 1 | 2 |\n";
    let mut runtime = open_in_runtime(&temp, quoted);
    select_grid_cell(&mut runtime, CellCoord::new(1, 0));
    click_key(&mut runtime, TABLE_GRID_ALIGN_CENTER);
    assert_eq!(
        grid_doc_text(&runtime),
        "> | A | B |\n> | :---: | ---: |\n> | 1 | 2 |\n",
        "the quote prefix and trailing newline survive the regenerated delimiter"
    );
    assert_eq!(parsed_grid_align(&runtime), [Align::Center, Align::Right]);

    let temp2 = TempDir::new().unwrap();
    let no_newline = "  | A | B |\n  | --- | --- |\n  | 1 | 2 |";
    let mut runtime = open_in_runtime(&temp2, no_newline);
    select_grid_cell(&mut runtime, CellCoord::new(1, 0));
    click_key(&mut runtime, TABLE_GRID_INSERT_COL_RIGHT);
    assert_eq!(
        grid_doc_text(&runtime),
        "  | A |  | B |\n  | --- | --- | --- |\n  | 1 |  | 2 |",
        "two-space indentation is kept on every new row and no trailing newline is added"
    );
    assert!(!grid_doc_text(&runtime).ends_with('\n'));
}

#[test]
fn structure_writes_refresh_the_viewer_and_editor_paths_and_respect_the_revision_guard() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.shared.set_headless();
    let mut tx = open_grid(&mut state, TABLE);
    let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("document");
    let before_revision = doc.revision();
    state.tables.grid_edit.cancel_edit(false, None);
    state.tables.grid_edit.select_cell(CellCoord::new(1, 2));
    assert!(state.apply_grid_structure(GridStructureAction::AlignCenter, &mut tx));
    assert_ne!(doc.revision(), before_revision, "the structural write advances the document revision");
    assert!(doc.text().text().contains("| :--- | :---: | :---: |"));
    assert!(state.active_tab().is_some_and(|tab| tab.view.dirty));
    let model = state.active_tab().and_then(|tab| tab.view.reader.clone()).expect("reparsed viewer model");
    let table = lmdv_render::table_refs(&model).into_iter().next().expect("table");
    assert_eq!(table.align, [Align::Left, Align::Center, Align::Center]);
    assert_eq!(state.table_grid().expect("grid").journal.len(), 1);

    // An external document edit changes the revision under the open grid; the
    // next structure action is refused and leaves the document untouched.
    doc.apply(0..0, "X");
    let text_before = doc.text().text().to_owned();
    state.tables.grid_edit.select_cell(CellCoord::new(2, 0));
    assert!(!state.apply_grid_structure(GridStructureAction::InsertColumnLeft, &mut tx));
    assert_eq!(doc.text().text(), text_before, "a stale structure action never overwrites the document");
    assert_eq!(state.table_grid().expect("grid").journal.len(), 1, "a refused action adds no journal step");
    assert!(state.ui.notice.as_ref().is_some_and(|notice| notice.text.contains("changed")));

    // Editor mode: the same structural path goes through the editor session,
    // staying unsaved and mirroring the buffer into the editor.
    let temp2 = TempDir::new().unwrap();
    let mut state = window(&temp2);
    let mut tx = Tx::default();
    let table = first_table(&mut state, TABLE);
    state.select_table(table);
    assert!(state.enter_editor(None, &mut tx));
    state.open_table_grid(&mut tx);
    let doc = state.active_tab().and_then(|tab| tab.document()).cloned().expect("editor document");
    state.tables.grid_edit.cancel_edit(false, None);
    state.tables.grid_edit.select_cell(CellCoord::new(1, 0));
    assert!(state.apply_grid_structure(GridStructureAction::InsertRowAbove, &mut tx));
    assert!(doc.text().text().contains("| Name | Role | Notes |\n| :--- | :---: | ---: |\n|  |  |  |\n| Alpha |"));
    let tab = state.active_tab().expect("tab");
    assert!(tab.view.dirty);
    assert!(tab.view.preview_pending);
    let editor = tab.view.editor.as_ref().expect("editor");
    assert_eq!(editor.text(), doc.text().text(), "the editor buffer holds the structural rewrite");
    assert!(!state.editor.after_save.contains_key(&doc.id), "editor saves stay explicit");
}
