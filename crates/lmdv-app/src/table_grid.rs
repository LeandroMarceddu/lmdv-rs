//! OI-250: the table grid editor.
//!
//! The grid edits a GFM table's *raw* Markdown cells from the document source,
//! never the drawn cells: inline markup, escapes and code spans round-trip
//! unchanged, and the alignment delimiter row is preserved verbatim. Only the
//! active cell mounts a `rune::text_input`; every other cell is plain text, so
//! even a 500-row table mounts one field. The field's model, the cell strings
//! and the undo/redo journal all live in app-owned state keyed by stable
//! row/column indices.
//!
//! Every committed cell edit is written back through the normal document path
//! (`EditorSession::replace_range` while editing, the shared buffer plus
//! `drive_parse` in the viewer) under a revision guard. Rune's per-field undo
//! is never allowed to mutate cells behind the journal's back.

use std::ops::Range;

use lmdv_md::Align;
use lmdv_render::{TableCell, TableRef};
use rune::{ClipboardContent, Key, KeyEvent, TextEdit, Tx};

use crate::tables::{
    FIRST_COLUMN_SHARE, HEADER_HEIGHT, ROW_HEIGHT, TableTarget, minimum_widths, natural_widths, plan_widths,
    preview_available,
};
use crate::window::{Mode, WindowState};

/// The grid editor's modal overlay root.
pub const TABLE_GRID_KEY: &str = "table-grid";
/// The grid editor's panel.
pub const TABLE_GRID_PANEL: &str = "table-grid-panel";
/// The `role("grid")` element inside the panel.
pub const TABLE_GRID_GRID: &str = "table-grid-grid";
/// The grid's scrolling viewport.
pub const TABLE_GRID_SCROLL: &str = "table-grid-scroll";
/// The Done button.
pub const TABLE_GRID_DONE: &str = "table-grid-done";
/// The close icon.
pub const TABLE_GRID_CLOSE: &str = "table-grid-close";
/// The key of row `row`'s `role("row")` element.
pub fn table_grid_row_key(row: usize) -> String {
    format!("table-grid-row-{row}")
}
/// The key of cell `(row, column)`.
pub fn table_grid_cell_key(row: usize, column: usize) -> String {
    format!("table-grid-r{row}-c{column}")
}
/// The key of the active cell's nested textbox.
pub fn table_grid_input_key(row: usize, column: usize) -> String {
    format!("table-grid-input-{row}-{column}")
}

/// Undo/redo journal cap; older steps fall off the front.
pub const GRID_JOURNAL_MAX: usize = 256;

/// Why a table cannot enter the grid editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridOpenError {
    /// The table lives in a list, quote or footnote container whose prefixes
    /// cannot be preserved line for line, or its rows disagree about their
    /// indentation.
    Unsupported,
    /// The source lines do not describe a readable GFM table.
    Malformed,
}

impl GridOpenError {
    /// The localized notice shown when the grid refuses to open.
    pub fn message(self) -> String {
        match self {
            Self::Unsupported => lmdv_i18n::t!("table.gridUnsupported").to_owned(),
            Self::Malformed => lmdv_i18n::t!("table.gridMalformed").to_owned(),
        }
    }
}

/// The source-level shape of one table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridSource {
    /// The identical prefix before the content on every row (spaces, tabs or
    /// quote markers). Empty for a normal top-level table; preserved verbatim
    /// for an indented table.
    pub prefix: String,
    /// The delimiter row's content after `prefix`, without its line ending.
    pub delimiter: String,
    /// Whether the table's last source line ended with `\n`.
    pub trailing_newline: bool,
    /// Raw cell Markdown, row 0 first (the header), padded to `columns`.
    pub rows: Vec<Vec<String>>,
    /// Alignment per column, as the parser saw the delimiter row.
    pub align: Vec<Align>,
    /// Column count.
    pub columns: usize,
}

impl GridSource {
    /// Serializes `rows` back to GFM Markdown, preserving the prefix, the
    /// delimiter row verbatim and the original trailing-newline choice.
    pub fn serialize(&self, rows: &[Vec<String>]) -> String {
        let mut out = String::new();
        let last = rows.len();
        for (index, row) in rows.iter().enumerate() {
            self.write_row(&mut out, row, index + 1 == last);
            if index == 0 {
                out.push_str(&self.prefix);
                out.push_str(&self.delimiter);
                if index + 1 < last || self.trailing_newline {
                    out.push('\n');
                }
            }
        }
        out
    }

    fn write_row(&self, out: &mut String, row: &[String], last: bool) {
        out.push_str(&self.prefix);
        out.push('|');
        for column in 0..self.columns {
            out.push(' ');
            let cell = row.get(column).map_or("", String::as_str);
            out.push_str(&escape_cell(cell));
            out.push_str(" |");
        }
        if !last || self.trailing_newline {
            out.push('\n');
        }
    }
}

/// Escapes one raw cell for a GFM table cell: unescaped `|` becomes `\|`, a
/// trailing odd run of backslashes is doubled so it cannot escape the closing
/// pipe, and line breaks become spaces. Already-escaped pipes and inline
/// Markdown escapes stay as written.
pub fn escape_cell(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 1);
    let mut backslashes = 0usize;
    for character in raw.chars() {
        match character {
            '\r' | '\n' => {
                backslashes = 0;
                out.push(' ');
            }
            '\\' => {
                backslashes += 1;
                out.push('\\');
            }
            '|' => {
                if backslashes.is_multiple_of(2) {
                    out.push('\\');
                }
                out.push('|');
                backslashes = 0;
            }
            other => {
                backslashes = 0;
                out.push(other);
            }
        }
    }
    if !backslashes.is_multiple_of(2) {
        out.push('\\');
    }
    out
}

/// Trims outer cell padding and folds line breaks, keeping Markdown escapes.
pub fn normalize_cell(text: &str) -> String {
    let text: String =
        text.chars().map(|character| if matches!(character, '\r' | '\n') { ' ' } else { character }).collect();
    text.trim_matches([' ', '\t']).to_owned()
}

/// Splits a GFM row's content (after the prefix) into raw cells.
pub fn split_row_cells(content: &str) -> Vec<String> {
    let trimmed = content.trim_matches([' ', '\t']);
    let body = if let Some(rest) = trimmed.strip_prefix('|') { rest } else { trimmed };
    let body = if ends_with_unescaped_pipe(body) { &body[..body.len() - 1] } else { body };
    let mut cells = Vec::new();
    let mut start = 0usize;
    let mut escaped = false;
    for (index, character) in body.char_indices() {
        match character {
            '\\' => escaped = !escaped,
            '|' if !escaped => {
                cells.push(normalize_cell(&body[start..index]));
                start = index + 1;
                escaped = false;
            }
            _ => escaped = false,
        }
    }
    cells.push(normalize_cell(&body[start..]));
    cells
}

fn ends_with_unescaped_pipe(text: &str) -> bool {
    let Some(without) = text.strip_suffix('|') else { return false };
    let backslashes = without.chars().rev().take_while(|&character| character == '\\').count();
    backslashes.is_multiple_of(2)
}

fn is_list_marker(rest: &str) -> bool {
    let mut chars = rest.chars().peekable();
    match chars.next() {
        Some('-' | '*' | '+') => matches!(chars.next(), Some(' ' | '\t')),
        Some(character) if character.is_ascii_digit() => {
            for next in chars.by_ref() {
                if next == '.' || next == ')' {
                    return matches!(chars.next(), Some(' ' | '\t'));
                }
                if !next.is_ascii_digit() {
                    return false;
                }
            }
            false
        }
        _ => false,
    }
}

fn is_footnote_label(rest: &str) -> bool {
    rest.starts_with("[^") && rest.find("]:").is_some()
}

fn is_delimiter_cell(cell: &str) -> bool {
    let cell = cell.trim();
    if cell.is_empty() {
        return false;
    }
    let cell = cell.strip_prefix(':').unwrap_or(cell);
    let cell = cell.strip_suffix(':').unwrap_or(cell);
    !cell.is_empty() && cell.chars().all(|character| character == '-')
}

/// Extracts a table's raw source lines and cells.
pub fn parse_grid_source(text: &str, table: &TableRef) -> Result<GridSource, GridOpenError> {
    if table.columns == 0 || table.source.start > text.len() || table.source.end > text.len() {
        return Err(GridOpenError::Malformed);
    }
    let line_count = table.rows.len() + 2;
    let start = text[..table.source.start].rfind('\n').map_or(0, |at| at + 1);
    let slice = text.get(start..).ok_or(GridOpenError::Malformed)?;
    let mut lines: Vec<&str> = Vec::with_capacity(line_count);
    let mut consumed = 0usize;
    for line in slice.split_inclusive('\n').take(line_count) {
        let without_newline = line.strip_suffix('\n').unwrap_or(line);
        let without_cr = without_newline.strip_suffix('\r').unwrap_or(without_newline);
        lines.push(without_cr);
        consumed += line.len();
    }
    if lines.len() != line_count || start + consumed < table.source.end {
        return Err(GridOpenError::Malformed);
    }
    let last_line_has_newline = slice.as_bytes().get(consumed.saturating_sub(1)) == Some(&b'\n');

    let mut prefix: Option<String> = None;
    let mut contents: Vec<&str> = Vec::with_capacity(lines.len());
    for line in &lines {
        let prefix_len = line
            .char_indices()
            .take_while(|&(_, character)| matches!(character, ' ' | '\t' | '>'))
            .last()
            .map_or(0, |(index, character)| index + character.len_utf8());
        let line_prefix = &line[..prefix_len];
        let rest = &line[prefix_len..];
        if rest.is_empty() {
            return Err(GridOpenError::Malformed);
        }
        if is_list_marker(rest) || is_footnote_label(rest) {
            return Err(GridOpenError::Unsupported);
        }
        if !rest.contains('|') {
            return Err(GridOpenError::Malformed);
        }
        match &prefix {
            Some(existing) if existing != line_prefix => return Err(GridOpenError::Unsupported),
            Some(_) => {}
            None => prefix = Some(line_prefix.to_owned()),
        }
        contents.push(rest);
    }
    let prefix = prefix.unwrap_or_default();
    let delimiter = contents.get(1).copied().ok_or(GridOpenError::Malformed)?.to_owned();
    let delimiter_cells = split_row_cells(&delimiter);
    if delimiter_cells.is_empty() || delimiter_cells.iter().any(|cell| !is_delimiter_cell(cell)) {
        return Err(GridOpenError::Malformed);
    }

    let columns = table.columns;
    let mut align = table.align.clone();
    align.resize(columns, Align::None);
    align.truncate(columns);
    let mut rows = Vec::with_capacity(line_count - 1);
    for (line_index, content) in contents.iter().enumerate() {
        if line_index == 1 {
            continue;
        }
        let mut cells = split_row_cells(content);
        cells.resize(columns, String::new());
        cells.truncate(columns);
        rows.push(cells);
    }
    if rows.is_empty() {
        return Err(GridOpenError::Malformed);
    }
    Ok(GridSource { prefix, delimiter, trailing_newline: last_line_has_newline, rows, align, columns })
}

/// One cell's before/after text inside a journal step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridChange {
    pub row: usize,
    pub column: usize,
    pub before: String,
    pub after: String,
}

/// One undoable grid step (one cell commit, one paste, one cut, one undo/redo
/// application).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GridStep {
    pub changes: Vec<GridChange>,
    /// The active cell to restore when this step is undone or redone.
    pub focus: (usize, usize),
}

/// An inclusive rectangular cell selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridRange {
    pub start_row: usize,
    pub start_column: usize,
    pub end_row: usize,
    pub end_column: usize,
}

impl GridRange {
    /// Orders the corners and clips them to a `rows` x `columns` grid.
    pub fn new(a: (usize, usize), b: (usize, usize), rows: usize, columns: usize) -> Option<Self> {
        if rows == 0 || columns == 0 {
            return None;
        }
        let row_a = a.0.min(rows - 1);
        let row_b = b.0.min(rows - 1);
        let column_a = a.1.min(columns - 1);
        let column_b = b.1.min(columns - 1);
        Some(Self {
            start_row: row_a.min(row_b),
            end_row: row_a.max(row_b),
            start_column: column_a.min(column_b),
            end_column: column_a.max(column_b),
        })
    }

    /// Whether `(row, column)` lies inside the range.
    pub fn contains(&self, row: usize, column: usize) -> bool {
        (self.start_row..=self.end_row).contains(&row) && (self.start_column..=self.end_column).contains(&column)
    }
}

/// The open table grid editor.
#[derive(Debug)]
pub struct TableGrid {
    /// The tab/document/model this grid was opened from.
    pub target: TableTarget,
    /// The table's source prefix, delimiter row and newline choice.
    pub prefix: String,
    pub delimiter: String,
    pub trailing_newline: bool,
    /// Raw cell Markdown rows (row 0 = header).
    pub rows: Vec<Vec<String>>,
    /// The rows as opened, for the dirty check.
    pub initial_rows: Vec<Vec<String>>,
    pub align: Vec<Align>,
    pub columns: usize,
    /// The table's byte range in the shared document, updated after own writes.
    pub source: Range<usize>,
    /// The document revision this grid is based on (guards stale writes).
    pub base_revision: u64,
    /// Active cell (row, column).
    pub active: (usize, usize),
    /// Whether the active cell's textbox owns the keyboard.
    pub editing: bool,
    /// The active cell's model. Rune's `text_input` binds this one field.
    pub edit: TextEdit,
    /// App-owned undo / redo stacks.
    pub journal: Vec<GridStep>,
    pub redo: Vec<GridStep>,
    /// Optional multi-cell selection for copy/cut.
    pub range: Option<GridRange>,
    /// The range's fixed anchor corner while Shift+arrows extend it.
    pub range_anchor: Option<(usize, usize)>,
    /// Planned column widths in points at 100%.
    pub natural: Vec<f32>,
    pub minimum: Vec<f32>,
    pub widths: Vec<f32>,
    pub available: f32,
    pub table_width: f32,
    pub overflow: bool,
    pub frozen: bool,
}

impl TableGrid {
    fn new(target: TableTarget, source: GridSource, doc_revision: u64, doc_range: Range<usize>, width: f32) -> Self {
        let initial_rows = source.rows.clone();
        let mut edit = TextEdit::new(source.rows.first().and_then(|row| row.first()).cloned().unwrap_or_default());
        edit.set_caret(edit.text.len());
        edit.focused = true;
        let mut grid = Self {
            target,
            prefix: source.prefix,
            delimiter: source.delimiter,
            trailing_newline: source.trailing_newline,
            rows: source.rows,
            initial_rows,
            align: source.align,
            columns: source.columns,
            source: doc_range,
            base_revision: doc_revision,
            active: (0, 0),
            editing: true,
            edit,
            journal: Vec::new(),
            redo: Vec::new(),
            range: None,
            range_anchor: None,
            natural: Vec::new(),
            minimum: Vec::new(),
            widths: Vec::new(),
            available: preview_available(width),
            table_width: 0.0,
            overflow: false,
            frozen: false,
        };
        grid.replan();
        grid
    }

    fn source_shape(&self) -> GridSource {
        GridSource {
            prefix: self.prefix.clone(),
            delimiter: self.delimiter.clone(),
            trailing_newline: self.trailing_newline,
            rows: Vec::new(),
            align: self.align.clone(),
            columns: self.columns,
        }
    }

    /// Serializes `rows` with this table's preserved shape.
    pub fn serialize_rows(&self, rows: &[Vec<String>]) -> String {
        self.source_shape().serialize(rows)
    }

    /// Whether any cell differs from the table as opened.
    pub fn is_dirty(&self) -> bool {
        self.rows != self.initial_rows
    }

    fn as_table_ref(&self, rows: &[Vec<String>]) -> TableRef {
        let cell = |row: &[String]| -> Vec<TableCell> {
            (0..self.columns).map(|column| TableCell::plain(row.get(column).cloned().unwrap_or_default())).collect()
        };
        let head = rows.first().map(|row| cell(row)).unwrap_or_default();
        let body = rows.iter().skip(1).map(|row| cell(row)).collect();
        TableRef {
            block: self.target.table.block.clone(),
            index: self.target.table.index,
            source: self.source.clone(),
            line: self.target.table.line,
            end_line: self.target.table.line + rows.len() + 1,
            align: self.align.clone(),
            head,
            rows: body,
            columns: self.columns,
        }
    }

    /// Recomputes widths from the current rows and the last available width.
    pub fn replan(&mut self) {
        let table = self.as_table_ref(&self.rows);
        self.natural = natural_widths(&table);
        self.minimum = minimum_widths(&table);
        self.plan();
    }

    fn plan(&mut self) {
        self.widths = plan_widths(&self.natural, &self.minimum, self.available.max(1.0));
        self.table_width = self.widths.iter().sum();
        self.overflow = self.table_width > self.available + 0.5;
        self.frozen =
            self.overflow && self.widths.first().is_some_and(|width| *width <= self.available * FIRST_COLUMN_SHARE);
    }

    /// Replans for a new window width; true when the available width changed.
    pub fn refit(&mut self, width: f32) -> bool {
        let available = preview_available(width);
        if (available - self.available).abs() < 0.5 {
            return false;
        }
        self.available = available;
        self.plan();
        true
    }

    /// The drawn width of `column`.
    pub fn column_width(&self, column: usize) -> f32 {
        self.widths.get(column).copied().unwrap_or(crate::tables::MIN_COLUMN)
    }

    /// The whole grid's drawn width.
    pub fn drawn_width(&self) -> f32 {
        self.table_width * self.zoom()
    }

    /// Grid cells are drawn at 100% (no zoom) so typing stays at one scale.
    pub fn zoom(&self) -> f32 {
        1.0
    }

    /// One body row's height.
    pub fn row_height(&self) -> f32 {
        ROW_HEIGHT
    }

    /// The header row's height.
    pub fn header_height(&self) -> f32 {
        HEADER_HEIGHT
    }

    /// The panel title: “Edit table: Name, Owner”.
    pub fn title(&self) -> String {
        let head = self
            .rows
            .first()
            .map(|row| row.iter().map(String::as_str).collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        format!("{}: {}", lmdv_i18n::t!("table.editTitle"), head)
    }

    /// The cell textbox's accessible label.
    pub fn cell_label(row: usize, column: usize) -> String {
        lmdv_i18n::t!("table.gridCell", "row" => (row + 1).to_string(), "col" => (column + 1).to_string())
    }

    /// Whether `(row, column)` is the active cell.
    pub fn is_active(&self, row: usize, column: usize) -> bool {
        self.active == (row, column)
    }

    /// Whether `(row, column)` is in the selected range (or is the active cell
    /// when there is no range).
    pub fn is_selected(&self, row: usize, column: usize) -> bool {
        match self.range {
            Some(range) => range.contains(row, column),
            None => self.is_active(row, column),
        }
    }

    /// The current copy/cut range: the explicit selection, else the active cell.
    pub fn selection_range(&self) -> Option<GridRange> {
        self.range.or_else(|| GridRange::new(self.active, self.active, self.rows.len(), self.columns))
    }

    pub(crate) fn load_active_edit(&mut self) {
        let value = self.rows.get(self.active.0).and_then(|row| row.get(self.active.1)).cloned().unwrap_or_default();
        self.edit.replace_text(value);
        self.edit.set_caret(self.edit.text.len());
        self.edit.focused = self.editing;
    }

    fn next_row(&self, delta: isize) -> usize {
        let last = self.rows.len().saturating_sub(1);
        self.active.0.saturating_add_signed(delta).min(last)
    }

    fn next_column(&self, delta: isize) -> usize {
        let last = self.columns.saturating_sub(1);
        self.active.1.saturating_add_signed(delta).min(last)
    }

    fn clear_range(&mut self) {
        self.range = None;
        self.range_anchor = None;
    }

    fn push_step(&mut self, step: GridStep) {
        self.journal.push(step);
        if self.journal.len() > GRID_JOURNAL_MAX {
            self.journal.remove(0);
        }
        self.redo.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GridWriteError {
    Stale,
}

impl WindowState {
    /// The open grid editor.
    pub fn table_grid(&self) -> Option<&TableGrid> {
        self.tables.grid.as_ref()
    }

    /// The `on_edit` accessor for the active cell's textbox.
    pub(crate) fn active_grid_edit(&mut self) -> &mut TextEdit {
        if let Some(grid) = self.tables.grid.as_mut() {
            return &mut grid.edit;
        }
        &mut self.editor.scratch
    }

    /// Opens the grid editor for the table the action bar last pointed at.
    pub(crate) fn open_table_grid(&mut self, tx: &mut Tx) {
        if self.tables.grid.is_some() {
            self.close_table_grid();
            return;
        }
        let Some(target) = self.table_target().cloned() else {
            self.notice(lmdv_i18n::t!("table.noTarget"));
            return;
        };
        let Some(document) = self.shared.docs().get(target.doc) else {
            self.notice(lmdv_i18n::t!("table.noTarget"));
            return;
        };
        let text = document.text().text().to_owned();
        let source = match parse_grid_source(&text, &target.table) {
            Ok(source) => source,
            Err(error) => {
                self.notice(error.message());
                return;
            }
        };
        let Some(doc_range) = grid_source_range(&text, &target.table, source.rows.len() + 1) else {
            self.notice(GridOpenError::Malformed.message());
            return;
        };
        let width = self.tables.viewport.get()[0].max(360.0);
        let grid = TableGrid::new(target, source, document.revision(), doc_range, width);
        let input = table_grid_input_key(grid.active.0, grid.active.1);
        self.tables.grid = Some(grid);
        self.tables.preview = None;
        self.tables.tools = None;
        tx.scroll_into_view(input.clone());
        tx.focus(input, false);
        tx.instant();
    }

    /// Closes the grid editor without touching the document.
    pub(crate) fn close_table_grid(&mut self) {
        self.tables.grid = None;
    }

    /// The Done button / Escape in navigation mode: commit the active edit,
    /// close the grid and, in the viewer, run the table tools' save path.
    pub(crate) fn finish_table_grid(&mut self, tx: &mut Tx) {
        if self.tables.grid.as_ref().is_some_and(|grid| grid.editing) {
            self.grid_commit_edit(tx);
        }
        let Some(grid) = self.tables.grid.take() else { return };
        let dirty = grid.is_dirty();
        let doc = grid.target.doc;
        let viewer =
            self.tabs.iter().find(|tab| tab.id == grid.target.tab).is_some_and(|tab| tab.view.mode == Mode::Viewer);
        if dirty {
            if viewer {
                self.request_save(doc, crate::editor::AfterSave::Dismiss, tx);
                self.notice(lmdv_i18n::t!("table.updated"));
            } else {
                self.notice(lmdv_i18n::t!("table.gridUpdated"));
            }
        }
    }

    /// Writes the grid's table into the shared document under the revision
    /// guard. The editor session path updates undo/dirty/preview through
    /// `editor_changed`; the viewer path mirrors the table tools' apply path.
    fn write_grid_markdown(&mut self, grid: &TableGrid, markdown: &str) -> Result<u64, GridWriteError> {
        if self.active_tab().map(|tab| tab.id) != Some(grid.target.tab)
            || self.active_document_id() != Some(grid.target.doc)
        {
            return Err(GridWriteError::Stale);
        }
        let Some(document) = self.shared.docs().get(grid.target.doc) else {
            return Err(GridWriteError::Stale);
        };
        if document.revision() != grid.base_revision {
            return Err(GridWriteError::Stale);
        }
        let len = document.text().text().len();
        if grid.source.start > grid.source.end || grid.source.end > len {
            return Err(GridWriteError::Stale);
        }
        let editing = self
            .active_tab()
            .is_some_and(|tab| tab.id == grid.target.tab && tab.view.mode == Mode::Editor && tab.view.editor.is_some());
        if editing {
            let changed = {
                let Some(tab) = self.active_tab_mut() else { return Err(GridWriteError::Stale) };
                let Some(editor) = tab.view.editor.as_mut() else { return Err(GridWriteError::Stale) };
                editor.replace_range(grid.source.clone(), markdown)
            };
            if changed {
                self.editor_changed();
            }
        } else {
            document.apply(grid.source.clone(), markdown);
            let dirty = document.is_dirty();
            for tab in self.tabs.iter_mut().filter(|tab| tab.document_id() == Some(grid.target.doc)) {
                tab.view.dirty = dirty;
            }
            self.drive_parse();
        }
        Ok(document.revision())
    }

    fn stale_grid_notice(&mut self) {
        self.notice(lmdv_i18n::t!("table.gridStale"));
    }

    /// Commits `new_rows` (and writes the serialized table) into `grid`'s
    /// document. On success updates the grid's row matrix, base revision,
    /// source range and planned widths.
    fn commit_grid_rows(&mut self, grid: &mut TableGrid, new_rows: Vec<Vec<String>>) -> bool {
        let markdown = grid.serialize_rows(&new_rows);
        match self.write_grid_markdown(grid, &markdown) {
            Ok(revision) => {
                grid.rows = new_rows;
                grid.base_revision = revision;
                grid.source.end = grid.source.start + markdown.len();
                grid.replan();
                true
            }
            Err(GridWriteError::Stale) => {
                self.stale_grid_notice();
                false
            }
        }
    }

    /// Commits the active cell's textbox into the grid and document as one
    /// journal step. True when a cell changed.
    pub(crate) fn grid_commit_edit(&mut self, tx: &mut Tx) -> bool {
        let _ = tx;
        let Some(mut grid) = self.tables.grid.take() else { return false };
        if !grid.editing {
            self.tables.grid = Some(grid);
            return false;
        }
        let (row, column) = grid.active;
        let Some(before) = grid.rows.get(row).and_then(|line| line.get(column)).cloned() else {
            self.tables.grid = Some(grid);
            return false;
        };
        let after = normalize_cell(&grid.edit.text);
        if before == after {
            grid.edit.replace_text(before);
            grid.edit.set_caret(grid.edit.text.len());
            grid.edit.focused = true;
            self.tables.grid = Some(grid);
            return false;
        }
        let mut rows = grid.rows.clone();
        rows[row][column] = after.clone();
        if !self.commit_grid_rows(&mut grid, rows) {
            self.tables.grid = Some(grid);
            return false;
        }
        grid.push_step(GridStep { changes: vec![GridChange { row, column, before, after }], focus: (row, column) });
        grid.edit.replace_text(grid.rows[row][column].clone());
        grid.edit.set_caret(grid.edit.text.len());
        grid.edit.focused = grid.editing;
        self.tables.grid = Some(grid);
        true
    }

    /// Enters edit mode on the active cell and focuses its textbox.
    pub(crate) fn grid_enter_edit(&mut self, tx: &mut Tx) {
        let Some(mut grid) = self.tables.grid.take() else { return };
        grid.editing = true;
        grid.clear_range();
        grid.load_active_edit();
        let key = table_grid_input_key(grid.active.0, grid.active.1);
        self.tables.grid = Some(grid);
        tx.scroll_into_view(key.clone());
        tx.focus(key, false);
        tx.instant();
    }

    /// Esc in edit mode: commits the cell and moves focus to the grid.
    pub(crate) fn grid_leave_edit(&mut self, tx: &mut Tx) {
        if self.tables.grid.as_ref().is_some_and(|grid| grid.editing) {
            self.grid_commit_edit(tx);
        }
        let Some(mut grid) = self.tables.grid.take() else { return };
        grid.editing = false;
        grid.edit.focused = false;
        grid.range = None;
        grid.range_anchor = None;
        if normalize_cell(&grid.edit.text)
            != grid.rows.get(grid.active.0).and_then(|row| row.get(grid.active.1)).cloned().unwrap_or_default()
        {
            grid.load_active_edit();
        }
        self.tables.grid = Some(grid);
        tx.focus(TABLE_GRID_GRID, false);
        tx.instant();
    }

    /// The active cell's textbox received a press: enter edit mode before
    /// Rune places the caret.
    pub(crate) fn grid_input_pressed(&mut self) {
        if let Some(grid) = self.tables.grid.as_mut() {
            grid.editing = true;
            grid.edit.focused = true;
        }
    }

    /// A single press on cell `(row, column)`: commit the current cell,
    /// activate the clicked one and leave edit mode until a double press or a
    /// key enters it.
    pub(crate) fn grid_click(&mut self, row: usize, column: usize, tx: &mut Tx) {
        let Some(grid) = self.tables.grid.as_ref() else { return };
        let rows = grid.rows.len();
        let columns = grid.columns;
        let row = row.min(rows.saturating_sub(1));
        let column = column.min(columns.saturating_sub(1));
        if grid.active == (row, column) {
            if !grid.editing {
                tx.focus(TABLE_GRID_GRID, false);
            }
            return;
        }
        if grid.editing {
            self.grid_commit_edit(tx);
        }
        let Some(mut grid) = self.tables.grid.take() else { return };
        grid.active = (row, column);
        grid.editing = false;
        grid.clear_range();
        grid.load_active_edit();
        grid.edit.focused = false;
        self.tables.grid = Some(grid);
        tx.focus(TABLE_GRID_GRID, false);
        tx.instant();
    }

    /// A double press on a cell: activate it and enter edit mode.
    pub(crate) fn grid_double_click(&mut self, row: usize, column: usize, tx: &mut Tx) {
        let Some(grid) = self.tables.grid.take() else { return };
        let rows = grid.rows.len();
        let columns = grid.columns;
        let row = row.min(rows.saturating_sub(1));
        let column = column.min(columns.saturating_sub(1));
        if grid.active != (row, column) {
            let was_editing = grid.editing;
            self.tables.grid = Some(grid);
            if was_editing {
                self.grid_commit_edit(tx);
            }
            let Some(mut grid) = self.tables.grid.take() else { return };
            grid.active = (row, column);
            grid.clear_range();
            self.tables.grid = Some(grid);
        }
        let Some(mut grid) = self.tables.grid.take() else { return };
        grid.editing = true;
        grid.load_active_edit();
        let key = table_grid_input_key(grid.active.0, grid.active.1);
        self.tables.grid = Some(grid);
        tx.scroll_into_view(key.clone());
        tx.focus(key, false);
        tx.instant();
    }

    fn grid_move_horizontal(&mut self, tx: &mut Tx, forward: bool) {
        if self.tables.grid.as_ref().is_some_and(|grid| grid.editing) {
            self.grid_commit_edit(tx);
        }
        let Some(mut grid) = self.tables.grid.take() else { return };
        let total = grid.rows.len().saturating_mul(grid.columns);
        if total == 0 {
            self.tables.grid = Some(grid);
            return;
        }
        let current = grid.active.0.saturating_mul(grid.columns).saturating_add(grid.active.1);
        let next = if forward { (current + 1) % total } else { (current + total - 1) % total };
        grid.active = (next / grid.columns, next % grid.columns);
        grid.editing = true;
        grid.clear_range();
        grid.load_active_edit();
        let key = table_grid_input_key(grid.active.0, grid.active.1);
        self.tables.grid = Some(grid);
        tx.scroll_into_view(key.clone());
        tx.focus(key, false);
        tx.instant();
    }

    fn grid_move_vertical(&mut self, tx: &mut Tx, delta: isize) {
        if self.tables.grid.as_ref().is_some_and(|grid| grid.editing) {
            self.grid_commit_edit(tx);
        }
        let Some(mut grid) = self.tables.grid.take() else { return };
        grid.active.0 = grid.next_row(delta);
        grid.editing = true;
        grid.clear_range();
        grid.load_active_edit();
        let key = table_grid_input_key(grid.active.0, grid.active.1);
        self.tables.grid = Some(grid);
        tx.scroll_into_view(key.clone());
        tx.focus(key, false);
        tx.instant();
    }

    fn grid_nav_move(&mut self, tx: &mut Tx, row_delta: isize, column_delta: isize, extend: bool) {
        let Some(mut grid) = self.tables.grid.take() else { return };
        let anchor = if extend { grid.range_anchor.unwrap_or(grid.active) } else { grid.active };
        if row_delta != 0 {
            grid.active.0 = grid.next_row(row_delta);
        }
        if column_delta != 0 {
            grid.active.1 = grid.next_column(column_delta);
        }
        if extend {
            grid.range_anchor = Some(anchor);
            grid.range = GridRange::new(anchor, grid.active, grid.rows.len(), grid.columns);
        } else {
            grid.clear_range();
        }
        grid.load_active_edit();
        self.tables.grid = Some(grid);
        tx.focus(TABLE_GRID_GRID, false);
        tx.instant();
    }

    /// The grid modal's key handler: navigation mode keys and modal chord
    /// swallowing (edit mode keys are handled by the active cell's textbox).
    pub(crate) fn table_grid_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(grid) = self.tables.grid.as_ref() else { return false };
        let (editing, composing) = (grid.editing, grid.edit.is_composing());
        if composing {
            return false;
        }
        if editing {
            if event.is_command('z') && !event.mods.alt {
                if event.mods.shift {
                    self.grid_redo(tx);
                } else {
                    self.grid_undo(tx);
                }
                return true;
            }
            if event.is_command('y') && !event.mods.alt && !event.mods.shift {
                self.grid_redo(tx);
                return true;
            }
            if event.is_command('c') && !event.mods.shift && !event.mods.alt {
                self.grid_copy_to_clipboard(false, tx);
                return true;
            }
            if event.is_command('x') && !event.mods.shift && !event.mods.alt {
                self.grid_copy_to_clipboard(true, tx);
                return true;
            }
            return event.mods.ctrl || event.mods.cmd || matches!(event.key, Key::Function(_));
        }
        if event.key == Key::Escape {
            self.table_grid_escape(tx);
            return true;
        }
        if event.is_command('z') && !event.mods.alt {
            if event.mods.shift {
                self.grid_redo(tx);
            } else {
                self.grid_undo(tx);
            }
            return true;
        }
        if event.is_command('y') && !event.mods.alt && !event.mods.shift {
            self.grid_redo(tx);
            return true;
        }
        if event.is_command('c') && !event.mods.shift && !event.mods.alt {
            self.grid_copy_to_clipboard(false, tx);
            return true;
        }
        if event.is_command('x') && !event.mods.shift && !event.mods.alt {
            self.grid_copy_to_clipboard(true, tx);
            return true;
        }
        let no_command = !event.mods.ctrl && !event.mods.cmd && !event.mods.alt && !event.mods.logo;
        if no_command && event.key == Key::Tab {
            self.grid_move_horizontal(tx, !event.mods.shift);
            return true;
        }
        if no_command {
            match &event.key {
                Key::Left => {
                    self.grid_nav_move(tx, 0, -1, event.mods.shift);
                    return true;
                }
                Key::Right => {
                    self.grid_nav_move(tx, 0, 1, event.mods.shift);
                    return true;
                }
                Key::Up => {
                    self.grid_nav_move(tx, -1, 0, event.mods.shift);
                    return true;
                }
                Key::Down => {
                    self.grid_nav_move(tx, 1, 0, event.mods.shift);
                    return true;
                }
                Key::Enter | Key::Function(2) => {
                    self.grid_enter_edit(tx);
                    return true;
                }
                Key::Text(text) if !text.is_empty() && !text.chars().any(|character| character.is_control()) => {
                    let text = text.clone();
                    if let Some(mut grid) = self.tables.grid.take() {
                        grid.editing = true;
                        grid.clear_range();
                        grid.load_active_edit();
                        grid.edit.insert(&text);
                        let key = table_grid_input_key(grid.active.0, grid.active.1);
                        grid.edit.focused = true;
                        self.tables.grid = Some(grid);
                        tx.scroll_into_view(key.clone());
                        tx.focus(key, false);
                        tx.instant();
                    }
                    return true;
                }
                Key::Backspace | Key::Delete => {
                    self.grid_enter_edit(tx);
                    return true;
                }
                _ => {}
            }
        }
        event.mods.ctrl || event.mods.cmd || matches!(event.key, Key::Function(_))
    }

    /// The active cell textbox's key handler.
    pub(crate) fn grid_cell_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(grid) = self.tables.grid.as_ref() else { return false };
        if grid.edit.is_composing() {
            return false;
        }
        if event.is_command('z') && !event.mods.alt {
            if event.mods.shift {
                self.grid_redo(tx);
            } else {
                self.grid_undo(tx);
            }
            return true;
        }
        if event.is_command('y') && !event.mods.alt && !event.mods.shift {
            self.grid_redo(tx);
            return true;
        }
        if event.is_command('c') && !event.mods.shift && !event.mods.alt {
            let has_selection = self.tables.grid.as_ref().is_some_and(|grid| !grid.edit.selected().is_empty());
            if has_selection {
                // Let Rune call `on_input_copy` on the active cell's field.
                return false;
            }
            self.grid_copy_to_clipboard(false, tx);
            return true;
        }
        if event.is_command('x') && !event.mods.shift && !event.mods.alt {
            let has_selection = self.tables.grid.as_ref().is_some_and(|grid| !grid.edit.selected().is_empty());
            if has_selection {
                return false;
            }
            self.grid_copy_to_clipboard(true, tx);
            return true;
        }
        let no_command = !event.mods.ctrl && !event.mods.cmd && !event.mods.alt && !event.mods.logo;
        if no_command && event.key == Key::Tab {
            self.grid_move_horizontal(tx, !event.mods.shift);
            return true;
        }
        if no_command && event.key == Key::Enter {
            self.grid_move_vertical(tx, if event.mods.shift { -1 } else { 1 });
            return true;
        }
        if event.key == Key::Escape && !event.mods.ctrl && !event.mods.cmd && !event.mods.alt && !event.mods.logo {
            self.grid_leave_edit(tx);
            return true;
        }
        false
    }

    /// Escape anywhere in the grid modal: leave edit mode, else close it.
    pub(crate) fn table_grid_escape(&mut self, tx: &mut Tx) {
        let Some(grid) = self.tables.grid.as_ref() else { return };
        if grid.edit.is_composing() {
            return;
        }
        if grid.editing {
            self.grid_leave_edit(tx);
        } else {
            self.finish_table_grid(tx);
        }
    }

    /// Applies a journal step in reverse (undo) or forward (redo).
    fn grid_history(&mut self, tx: &mut Tx, undo: bool) -> bool {
        let Some(mut grid) = self.tables.grid.take() else { return false };
        if grid.edit.is_composing() {
            self.tables.grid = Some(grid);
            return false;
        }
        if grid.editing {
            let current = normalize_cell(&grid.edit.text);
            let stored =
                grid.rows.get(grid.active.0).and_then(|row| row.get(grid.active.1)).cloned().unwrap_or_default();
            if current != stored {
                grid.load_active_edit();
                grid.edit.focused = true;
                self.tables.grid = Some(grid);
                return true;
            }
        }
        let step = if undo { grid.journal.last().cloned() } else { grid.redo.last().cloned() };
        let Some(step) = step else {
            self.tables.grid = Some(grid);
            return true;
        };
        let mut rows = grid.rows.clone();
        if undo {
            for change in step.changes.iter().rev() {
                if let Some(cell) = rows.get_mut(change.row).and_then(|row| row.get_mut(change.column)) {
                    *cell = change.before.clone();
                }
            }
        } else {
            for change in &step.changes {
                if let Some(cell) = rows.get_mut(change.row).and_then(|row| row.get_mut(change.column)) {
                    *cell = change.after.clone();
                }
            }
        }
        if !self.commit_grid_rows(&mut grid, rows) {
            self.tables.grid = Some(grid);
            return true;
        }
        if undo {
            grid.journal.pop();
            grid.redo.push(step.clone());
        } else {
            grid.redo.pop();
            grid.journal.push(step.clone());
        }
        grid.active =
            (step.focus.0.min(grid.rows.len().saturating_sub(1)), step.focus.1.min(grid.columns.saturating_sub(1)));
        grid.clear_range();
        grid.load_active_edit();
        let key = grid.editing.then(|| table_grid_input_key(grid.active.0, grid.active.1));
        self.tables.grid = Some(grid);
        if let Some(key) = key {
            tx.scroll_into_view(key.clone());
            tx.focus(key, false);
        }
        tx.instant();
        true
    }

    /// The grid's own undo (`Ctrl+Z`).
    pub(crate) fn grid_undo(&mut self, tx: &mut Tx) -> bool {
        self.grid_history(tx, true)
    }

    /// The grid's own redo (`Ctrl+Shift+Z` / `Ctrl+Y`).
    pub(crate) fn grid_redo(&mut self, tx: &mut Tx) -> bool {
        self.grid_history(tx, false)
    }

    /// Handles a paste into the active cell's textbox. TSV with tabs or
    /// newlines fills a rectangular range starting at the active cell as one
    /// journal step; plain single-cell pastes fall through to the field.
    pub(crate) fn grid_paste(&mut self, content: &ClipboardContent, tx: &mut Tx) -> bool {
        let Some(grid) = self.tables.grid.as_ref() else { return false };
        if grid.edit.is_composing() {
            return false;
        }
        let text = content.text();
        if !text.contains(['\t', '\n']) {
            return false;
        }
        let pasted = crate::table_tools::from_tsv(text);
        if pasted.is_empty() {
            return true;
        }
        let Some(mut grid) = self.tables.grid.take() else { return false };
        let start = grid.active;
        let mut rows = grid.rows.clone();
        let mut changes = Vec::new();
        let mut last_row = start.0;
        let mut last_column = start.1;
        for (row_offset, pasted_row) in pasted.iter().enumerate() {
            let row = start.0 + row_offset;
            if row >= rows.len() {
                break;
            }
            for (column_offset, value) in pasted_row.iter().enumerate() {
                let column = start.1 + column_offset;
                if column >= grid.columns {
                    break;
                }
                let after = normalize_cell(value);
                let before = rows[row][column].clone();
                last_row = last_row.max(row);
                last_column = last_column.max(column);
                if before != after {
                    rows[row][column] = after.clone();
                    changes.push(GridChange { row, column, before, after });
                }
            }
        }
        if changes.is_empty() {
            self.tables.grid = Some(grid);
            return true;
        }
        if !self.commit_grid_rows(&mut grid, rows) {
            self.tables.grid = Some(grid);
            return true;
        }
        grid.push_step(GridStep { changes, focus: start });
        grid.range = GridRange::new(start, (last_row, last_column), grid.rows.len(), grid.columns);
        grid.range_anchor = None;
        grid.load_active_edit();
        let key = grid.editing.then(|| table_grid_input_key(grid.active.0, grid.active.1));
        self.tables.grid = Some(grid);
        if let Some(key) = key {
            tx.focus(key, false);
        }
        tx.instant();
        true
    }

    /// Copies (or cuts) the active cell or selected range as TSV.
    pub(crate) fn grid_copy(&mut self, cut: bool, tx: &mut Tx) -> Option<ClipboardContent> {
        let grid = self.tables.grid.as_ref()?;
        if grid.edit.is_composing() {
            return None;
        }
        if grid.editing {
            self.grid_commit_edit(tx);
        }
        let grid = self.tables.grid.as_ref()?;
        let range = grid.selection_range()?;
        let mut matrix = Vec::new();
        for row in range.start_row..=range.end_row {
            let mut line = Vec::new();
            for column in range.start_column..=range.end_column {
                line.push(grid.rows.get(row).and_then(|cells| cells.get(column)).cloned().unwrap_or_default());
            }
            matrix.push(line);
        }
        let tsv = crate::table_tools::to_tsv(&matrix);
        if cut {
            let mut grid = self.tables.grid.take()?;
            let mut rows = grid.rows.clone();
            let mut changes = Vec::new();
            for row in range.start_row..=range.end_row {
                let Some(cells) = rows.get_mut(row) else { continue };
                for column in range.start_column..=range.end_column {
                    let Some(cell) = cells.get_mut(column) else { continue };
                    if !cell.is_empty() {
                        let before = std::mem::take(cell);
                        changes.push(GridChange { row, column, before, after: String::new() });
                    }
                }
            }
            if !changes.is_empty() {
                if self.commit_grid_rows(&mut grid, rows) {
                    grid.push_step(GridStep { changes, focus: grid.active });
                    grid.load_active_edit();
                    let key = grid.editing.then(|| table_grid_input_key(grid.active.0, grid.active.1));
                    self.tables.grid = Some(grid);
                    if let Some(key) = key {
                        tx.focus(key, false);
                    }
                    tx.instant();
                    return Some(ClipboardContent::new(tsv));
                }
                self.tables.grid = Some(grid);
                return Some(ClipboardContent::new(tsv));
            }
            self.tables.grid = Some(grid);
        }
        Some(ClipboardContent::new(tsv))
    }

    fn grid_copy_to_clipboard(&mut self, cut: bool, tx: &mut Tx) -> bool {
        let Some(content) = self.grid_copy(cut, tx) else { return false };
        tx.copy(content.text().to_owned());
        true
    }

    /// Poll hook: refits on resize and closes a grid whose document changed
    /// outside its own writes (revision guard).
    pub(crate) fn poll_table_grid(&mut self, _now: f64, _tx: &mut Tx) -> bool {
        let width = self.tables.viewport.get()[0].max(360.0);
        let (changed, tab, doc, base_revision) = {
            let Some(grid) = self.tables.grid.as_mut() else { return false };
            (grid.refit(width), grid.target.tab, grid.target.doc, grid.base_revision)
        };
        let doc_current = self.active_tab().map(|tab| tab.id) == Some(tab) && self.active_document_id() == Some(doc);
        let revision = if doc_current { self.shared.docs().get(doc).map(|document| document.revision()) } else { None };
        if revision != Some(base_revision) {
            self.tables.grid = None;
            self.notice(lmdv_i18n::t!("table.gridStale"));
            return true;
        }
        changed
    }
}

/// The line-expanded source range of the table.
fn grid_source_range(text: &str, table: &TableRef, line_count: usize) -> Option<Range<usize>> {
    if table.source.start > text.len() || table.source.end > text.len() {
        return None;
    }
    let start = text[..table.source.start].rfind('\n').map_or(0, |at| at + 1);
    let mut consumed = 0usize;
    let mut lines = 0usize;
    for line in text[start..].split_inclusive('\n').take(line_count) {
        consumed += line.len();
        lines += 1;
    }
    if lines != line_count || start + consumed < table.source.end {
        return None;
    }
    Some(start..start + consumed)
}
