//! OI-250 tests: raw GFM cell extraction/serialization, the upstream
//! `EditableGrid` table editor, its app-owned journal, clipboard, write-back
//! and the headless tree proof.

use lmdv_md::Align;
use rune::{ClipboardContent, ElementInfo, Key, KeyEvent, Mods, Tx};
use rune_kit::CellCoord;
use tempfile::TempDir;

use crate::table_grid::{
    TABLE_GRID_CLOSE, TABLE_GRID_DONE, TABLE_GRID_HSCROLL, TABLE_GRID_KEY, TABLE_GRID_PANEL, escape_cell,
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

    let tree = runtime.accessibility_json();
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
