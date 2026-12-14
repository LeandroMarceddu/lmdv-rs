//! The editor's UX layer: find/replace bar, format bar, `/` block menu and
//! go-to-line (E-20–E-31).
//!
//! Every text change still goes through the shared document: the widgets edit
//! the same [`EditorSession`] the source field binds, and each command calls
//! [`WindowState::editor_changed`] so the preview, draft timer and dirty flag
//! see it. The pure Markdown operations live in [`lmdv_edit::format`]; this
//! module only maps keys and buttons onto them, keeps the per-tab bar state and
//! computes the format bar's pressed state.
//!
//! The renderer has no paint-only highlight API yet (OI-043), so find shows the
//! current match through the source field's own selection instead of fake
//! highlights.

use std::ops::Range;

use lmdv_edit::{
    BlockEditKind, BlockKind, EditorSession, LinePrefix, MarkdownContext, cached_markdown_context, delete_line,
    duplicate_line, goto_line, insert_link, move_line_down, move_line_up, select_line, set_heading, toggle_comment,
    toggle_line_prefix, toggle_wrap,
};
use rune::{Key, KeyEvent, TextEdit, TextStyle, Tx};

use crate::window::{Mode, Tab, WindowState};

/// E-37: the editor's font size is 87.5% of the reading size (14 pt at the
/// 16 pt default, 19.25 pt at 22).
pub const EDITOR_FONT_SCALE: f32 = 0.875;
/// The editor's line spacing, as the original CodeMirror scroller sets it.
pub const EDITOR_LINE_RATIO: f32 = 1.6;

/// The source field's two metrics for one reading size (E-37).
///
/// The field's monospaced family stays the kit's; only the size and the
/// proportional line height follow the reading size. Changing the Aa size
/// rebuilds the view, so the field re-measures at the next frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorMetrics {
    /// The field's font size in points.
    pub size: f32,
    /// The field's line height in points.
    pub line_height: f32,
}

impl EditorMetrics {
    /// The metrics of a reading size in points (13–22 in the settings).
    pub fn for_reader(size: u16) -> Self {
        let size = f32::from(size.max(1)) * EDITOR_FONT_SCALE;
        Self { size, line_height: size * EDITOR_LINE_RATIO }
    }

    /// The field style: `base`'s family and weight at the editor's metrics.
    pub fn field(self, base: TextStyle) -> TextStyle {
        TextStyle { size: self.size, line_height: self.line_height, ..base }
    }
}

/// The key of the source field's scroll viewport.
pub const SOURCE_SCROLL_KEY: &str = "editor-scroll";
/// The key of the source text field.
pub const SOURCE_FIELD_KEY: &str = "editor-source";
/// The find bar's query field.
pub const FIND_QUERY_KEY: &str = "find-query";
/// The find bar's replace field.
pub const FIND_REPLACE_KEY: &str = "find-replace";
/// The go-to-line field.
pub const GOTO_FIELD_KEY: &str = "goto-line";
/// The toolbar's live-preview toggle, the control Esc then Tab hands the
/// keyboard to when it leaves the editor (E-33).
pub const PREVIEW_TOGGLE_KEY: &str = "toggle-preview";

/// The find bar's two text fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindField {
    /// The query.
    Query,
    /// The replacement.
    Replace,
}

/// Per-tab find bar widgets. The session owns the query/options and hits; these
/// two fields are what `text_input` binds.
#[derive(Clone, Debug, Default)]
pub struct FindBar {
    /// The bar is visible.
    pub open: bool,
    /// The query field.
    pub query: TextEdit,
    /// The replacement field.
    pub replace: TextEdit,
    /// The selection the bar opened on, so typing picks the first match after it.
    pub anchor: usize,
}

/// The `/` block menu's state for one tab.
#[derive(Clone, Debug, Default)]
pub struct SlashMenu {
    /// The menu is showing.
    pub open: bool,
    /// Byte offset just after the line's indentation, where `/` starts.
    pub start: usize,
    /// The text after `/`, used as the filter.
    pub query: String,
    /// The highlighted row.
    pub selected: usize,
}

/// The go-to-line prompt.
#[derive(Clone, Debug, Default)]
pub struct GotoLine {
    /// The line number field.
    pub input: TextEdit,
    /// Why the last attempt was refused.
    pub error: Option<String>,
}

/// One row in the `/` menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashItem {
    /// The command id the row runs.
    pub command: &'static str,
    /// The localized label the row shows.
    pub label: String,
    /// Words the filter may match.
    pub keywords: String,
}

/// The most wiki-link suggestions listed at once (OI-248).
pub const WIKI_SUGGEST_MAX: usize = 12;

/// One document suggested by the `[[` wiki-link autocomplete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WikiItem {
    /// The file stem inserted inside `[[…]]`.
    pub name: String,
    /// The folder the document lives in, for the secondary label.
    pub detail: String,
}

/// Per-tab `[[` wiki-link autocomplete state (OI-248). Computing suggestions
/// reads only the file browser's existing listing cache; no handler touches
/// disk.
#[derive(Clone, Debug, Default)]
pub struct WikiMenu {
    /// The menu is showing.
    pub open: bool,
    /// Byte offset of the opening `[[` in the editor text.
    pub start: usize,
    /// The text typed after `[[` before the caret.
    pub query: String,
    /// The highlighted suggestion.
    pub selected: usize,
    /// The bounded, ranked suggestions.
    pub items: Vec<WikiItem>,
}

/// A text transform command over the editor selection (OI-247). When the
/// selection is collapsed, the whole current line is the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextTransform {
    /// Capitalise the first letter of each word and lowercase the rest.
    TitleCase,
    /// Convert the selection to uppercase.
    Uppercase,
    /// Convert the selection to lowercase.
    Lowercase,
    /// Sort the selected lines.
    SortLines,
    /// Remove duplicate selected lines, keeping the first occurrence.
    DedupeLines,
    /// Toggle existing `- [ ]` / `- [x]` task checkboxes on the selected lines.
    ToggleTask,
    /// Renumber ordered list items on the selected lines.
    RenumberList,
}

/// A formatting, line or block command. The format bar, the editor keymap and
/// the `/` menu all map onto one of these and then onto a command id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatAction {
    /// Toggle an inline marker.
    Wrap(&'static str),
    /// Set an ATX heading level (0 removes it).
    Heading(u8),
    /// Toggle a list or quote prefix.
    Prefix(LinePrefix),
    /// Wrap the selection in a link.
    Link,
    /// Insert a block template.
    Block(BlockKind),
    /// Toggle the HTML/fence comment.
    Comment,
    /// Move the selected lines up.
    MoveLineUp,
    /// Move the selected lines down.
    MoveLineDown,
    /// Duplicate the selected lines.
    DuplicateLine,
    /// Delete the selected lines.
    DeleteLine,
    /// Select the touched lines.
    SelectLine,
}

impl FormatAction {
    /// The command id shared by keyboard, buttons and the `/` menu.
    pub fn command_id(self) -> &'static str {
        match self {
            Self::Wrap("**") => "edit.bold",
            Self::Wrap("*") => "edit.italic",
            Self::Wrap("~~") => "edit.strike",
            Self::Wrap("`") => "edit.code",
            Self::Wrap(_) => "edit.bold",
            Self::Heading(1) => "edit.heading-1",
            Self::Heading(2) => "edit.heading-2",
            Self::Heading(3) => "edit.heading-3",
            Self::Heading(_) => "edit.paragraph",
            Self::Prefix(LinePrefix::Bullet) => "edit.list-bullet",
            Self::Prefix(LinePrefix::Ordered) => "edit.list-ordered",
            Self::Prefix(LinePrefix::Task) => "edit.list-task",
            Self::Prefix(LinePrefix::Quote) => "edit.quote",
            Self::Link => "edit.link",
            Self::Block(BlockKind::Table) => "edit.insert-table",
            Self::Block(BlockKind::Mermaid) => "edit.insert-mermaid",
            Self::Block(BlockKind::Math) => "edit.insert-math",
            Self::Block(BlockKind::Code) => "edit.insert-code-block",
            Self::Block(BlockKind::Note) => "edit.insert-note",
            Self::Block(BlockKind::Tip) => "edit.insert-tip",
            Self::Block(BlockKind::Warning) => "edit.insert-warning",
            Self::Block(BlockKind::Divider) => "edit.insert-divider",
            Self::Comment => "edit.comment",
            Self::MoveLineUp => "edit.move-line-up",
            Self::MoveLineDown => "edit.move-line-down",
            Self::DuplicateLine => "edit.duplicate-line",
            Self::DeleteLine => "edit.delete-line",
            Self::SelectLine => "edit.select-line",
        }
    }

    /// The localized label the format bar and `/` menu show.
    pub fn label(self) -> &'static str {
        match self {
            Self::Wrap("**") => lmdv_i18n::t!("cmd.bold"),
            Self::Wrap("*") => lmdv_i18n::t!("cmd.italic"),
            Self::Wrap("~~") => lmdv_i18n::t!("cmd.strike"),
            Self::Wrap("`") => lmdv_i18n::t!("cmd.code"),
            Self::Wrap(_) => lmdv_i18n::t!("cmd.bold"),
            Self::Heading(1) => lmdv_i18n::t!("cmd.h1"),
            Self::Heading(2) => lmdv_i18n::t!("cmd.h2"),
            Self::Heading(3) => lmdv_i18n::t!("cmd.h3"),
            Self::Heading(_) => lmdv_i18n::t!("cmd.paragraph"),
            Self::Prefix(LinePrefix::Bullet) => lmdv_i18n::t!("cmd.bullet"),
            Self::Prefix(LinePrefix::Ordered) => lmdv_i18n::t!("cmd.ordered"),
            Self::Prefix(LinePrefix::Task) => lmdv_i18n::t!("cmd.task"),
            Self::Prefix(LinePrefix::Quote) => lmdv_i18n::t!("cmd.quote"),
            Self::Link => lmdv_i18n::t!("cmd.link"),
            Self::Block(BlockKind::Table) => lmdv_i18n::t!("cmd.table"),
            Self::Block(BlockKind::Mermaid) => lmdv_i18n::t!("cmd.diagram"),
            Self::Block(BlockKind::Math) => lmdv_i18n::t!("cmd.math"),
            Self::Block(BlockKind::Code) => lmdv_i18n::t!("cmd.codeblock"),
            Self::Block(BlockKind::Note) => lmdv_i18n::t!("cmd.note"),
            Self::Block(BlockKind::Tip) => lmdv_i18n::t!("cmd.tip"),
            Self::Block(BlockKind::Warning) => lmdv_i18n::t!("cmd.warning"),
            Self::Block(BlockKind::Divider) => lmdv_i18n::t!("cmd.divider"),
            Self::Comment => lmdv_i18n::t!("cmd.comment"),
            Self::MoveLineUp => lmdv_i18n::t!("cmd.moveLineUp"),
            Self::MoveLineDown => lmdv_i18n::t!("cmd.moveLineDown"),
            Self::DuplicateLine => lmdv_i18n::t!("cmd.copyLineDown"),
            Self::DeleteLine => lmdv_i18n::t!("cmd.deleteLine"),
            Self::SelectLine => lmdv_i18n::t!("cmd.selectLine"),
        }
    }

    /// Extra filter words for the `/` menu.
    pub fn keywords(self) -> String {
        match self {
            Self::Heading(1) => format!("h1 title {}", lmdv_i18n::t!("kw.h1")),
            Self::Heading(2) => format!("h2 subtitle {}", lmdv_i18n::t!("kw.h2")),
            Self::Heading(3) => "h3".to_owned(),
            Self::Prefix(LinePrefix::Bullet) => format!("ul {}", lmdv_i18n::t!("kw.bullet")),
            Self::Prefix(LinePrefix::Ordered) => format!("ol {}", lmdv_i18n::t!("kw.ordered")),
            Self::Prefix(LinePrefix::Task) => lmdv_i18n::t!("kw.task").to_owned(),
            Self::Prefix(LinePrefix::Quote) => lmdv_i18n::t!("kw.quote").to_owned(),
            Self::Block(BlockKind::Table) => lmdv_i18n::t!("kw.table").to_owned(),
            Self::Block(BlockKind::Mermaid) => lmdv_i18n::t!("kw.diagram").to_owned(),
            Self::Block(BlockKind::Math) => lmdv_i18n::t!("kw.math").to_owned(),
            Self::Block(BlockKind::Code) => lmdv_i18n::t!("kw.codeblock").to_owned(),
            Self::Block(BlockKind::Note) => lmdv_i18n::t!("kw.note").to_owned(),
            Self::Block(BlockKind::Tip) => lmdv_i18n::t!("kw.tip").to_owned(),
            Self::Block(BlockKind::Warning) => lmdv_i18n::t!("kw.warning").to_owned(),
            Self::Block(BlockKind::Divider) => lmdv_i18n::t!("kw.divider").to_owned(),
            _ => String::new(),
        }
    }
}

/// The format bar's pressed state, read from the selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FormatState {
    /// The selection/caret is bold.
    pub bold: bool,
    /// It is italic.
    pub italic: bool,
    /// It is struck through.
    pub strike: bool,
    /// It is inline code.
    pub code: bool,
    /// The heading level of the first selected line (0: none). ATX markers and
    /// Setext underlines (`===` H1, `---` H2) both count (E-25).
    pub heading: u8,
    /// The first selected line is a bullet list.
    pub bullet: bool,
    /// It is an ordered list.
    pub ordered: bool,
    /// It is a task list.
    pub task: bool,
    /// It is a quote.
    pub quote: bool,
}

/// The format bar's two dropdown menus (E-22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatMenu {
    /// Table, code, math, diagram, the three callouts and the divider.
    Insert,
    /// Find/replace, go-to-line, the line commands and spellcheck.
    Tools,
}

/// One row of a format-bar menu (E-22).
///
/// Block inserts and line commands reuse [`FormatAction`], so a menu press, a
/// chord and a `/` row all run the same command. The remaining rows open the
/// editor's transient UI or toggle the checker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatMenuRow {
    /// A block insert or a line command.
    Action(FormatAction),
    /// Open the find bar.
    Find,
    /// Open the find bar with its replace row.
    Replace,
    /// Open the go-to-line prompt.
    GoToLine,
    /// Turn the Linux spellchecker on or off.
    Spellcheck,
}

impl FormatMenuRow {
    /// The command id the row runs; `None` for the direct toggle.
    pub fn command(self) -> Option<&'static str> {
        match self {
            Self::Action(action) => Some(action.command_id()),
            Self::Find => Some("edit.find"),
            Self::Replace => Some("edit.replace"),
            Self::GoToLine => Some("edit.goto-line"),
            Self::Spellcheck => None,
        }
    }

    /// The localized row label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Action(action) => action.label(),
            Self::Find => lmdv_i18n::t!("cm.find"),
            Self::Replace => lmdv_i18n::t!("cmd.find"),
            Self::GoToLine => lmdv_i18n::t!("cm.gotoLine"),
            Self::Spellcheck => lmdv_i18n::t!("cmd.spell"),
        }
    }

    /// The shortcut the row shows beside its label.
    pub fn shortcut(self) -> Option<&'static str> {
        match self {
            Self::Action(FormatAction::MoveLineUp) => Some("Alt+↑"),
            Self::Action(FormatAction::MoveLineDown) => Some("Alt+↓"),
            Self::Action(FormatAction::DuplicateLine) => Some("Shift+Alt+↓"),
            Self::Action(FormatAction::DeleteLine) => Some("Ctrl+Shift+K"),
            Self::Action(FormatAction::SelectLine) => Some("Alt+L"),
            Self::Find => Some("Ctrl+F"),
            Self::Replace => Some("Ctrl+H"),
            Self::GoToLine => Some("Ctrl+G"),
            _ => None,
        }
    }
}

/// The Insert menu's block rows, in the spec's order (E-22). These are the
/// `/` menu's block inserts without its headings/lists, which have their own
/// buttons in the bar.
pub const FORMAT_INSERT_ROWS: [FormatMenuRow; 8] = [
    FormatMenuRow::Action(FormatAction::Block(BlockKind::Table)),
    FormatMenuRow::Action(FormatAction::Block(BlockKind::Code)),
    FormatMenuRow::Action(FormatAction::Block(BlockKind::Math)),
    FormatMenuRow::Action(FormatAction::Block(BlockKind::Mermaid)),
    FormatMenuRow::Action(FormatAction::Block(BlockKind::Note)),
    FormatMenuRow::Action(FormatAction::Block(BlockKind::Tip)),
    FormatMenuRow::Action(FormatAction::Block(BlockKind::Warning)),
    FormatMenuRow::Action(FormatAction::Block(BlockKind::Divider)),
];

/// The Tools menu's rows (E-22): find and replace, go-to-line, the line
/// commands, then the checker. The view draws a divider before row 3 and
/// before the last row.
pub const FORMAT_TOOLS_ROWS: [FormatMenuRow; 9] = [
    FormatMenuRow::Find,
    FormatMenuRow::Replace,
    FormatMenuRow::GoToLine,
    FormatMenuRow::Action(FormatAction::MoveLineUp),
    FormatMenuRow::Action(FormatAction::MoveLineDown),
    FormatMenuRow::Action(FormatAction::DuplicateLine),
    FormatMenuRow::Action(FormatAction::DeleteLine),
    FormatMenuRow::Action(FormatAction::SelectLine),
    FormatMenuRow::Spellcheck,
];

/// The block inserts, in the `/` menu's order (E-28). Headings and lists are
/// blocks there too, as in the original.
const SLASH_ACTIONS: [FormatAction; 15] = [
    FormatAction::Heading(1),
    FormatAction::Heading(2),
    FormatAction::Heading(3),
    FormatAction::Prefix(LinePrefix::Bullet),
    FormatAction::Prefix(LinePrefix::Ordered),
    FormatAction::Prefix(LinePrefix::Task),
    FormatAction::Prefix(LinePrefix::Quote),
    FormatAction::Block(BlockKind::Table),
    FormatAction::Block(BlockKind::Mermaid),
    FormatAction::Block(BlockKind::Math),
    FormatAction::Block(BlockKind::Code),
    FormatAction::Block(BlockKind::Note),
    FormatAction::Block(BlockKind::Tip),
    FormatAction::Block(BlockKind::Warning),
    FormatAction::Block(BlockKind::Divider),
];

/// The `/` menu rows matching `query` at the start of any label or keyword
/// word. An empty query shows every row.
pub fn slash_items(query: &str) -> Vec<SlashItem> {
    let query = query.trim().to_ascii_lowercase();
    SLASH_ACTIONS
        .iter()
        .filter_map(|&action| {
            let label = action.label().to_owned();
            let keywords = action.keywords();
            if !query.is_empty() {
                let haystack = format!("{label} {keywords}").to_ascii_lowercase();
                let matches_word = haystack.split_whitespace().any(|word| word.starts_with(&query));
                if !matches_word {
                    return None;
                }
            }
            Some(SlashItem { command: action.command_id(), label, keywords })
        })
        .collect()
}

/// The format bar's state for a tab.
///
/// The inline markers are selection-local and stay lexical; the `code` button
/// reads the bounded syntax tree so a caret inside a fence, an indented block
/// or an inline span shows as code without a per-frame whole-document parse
/// (OI-061). The tree is cached by the field's revision, so an edit cannot
/// leave the pressed state behind the caret.
pub fn format_state(tab: &Tab) -> FormatState {
    let Some(editor) = tab.view.editor.as_ref() else { return FormatState::default() };
    let (field, selection) = match format_context(editor) {
        Some(context) => context,
        None => return FormatState::default(),
    };
    let text = &field.text;
    let (from, to) = (selection.start.min(text.len()), selection.end.min(text.len()));
    let (from, to) = if from <= to { (from, to) } else { (to, from) };
    let line_start = text[..from].rfind('\n').map_or(0, |offset| offset + 1);
    let line_end = text[from..].find('\n').map_or(text.len(), |offset| from + offset);
    let line = &text[line_start..line_end];
    let context = cached_markdown_context(editor.revision(), text, from);
    let probe = syntax_probe(from, text.len());

    let mut state = FormatState {
        bold: marker_active(text, from, to, "**"),
        italic: marker_active(text, from, to, "*"),
        strike: marker_active(text, from, to, "~~"),
        code: marker_active(text, from, to, "`") || context.in_code(probe),
        heading: heading_level(text, line_start, line_end),
        ..FormatState::default()
    };
    if let Some((_, kind)) = list_prefix(line) {
        match kind {
            ListKind::Bullet => state.bullet = true,
            ListKind::Ordered => state.ordered = true,
            ListKind::Task => state.task = true,
        }
    }
    state.quote = line.trim_start().starts_with('>');
    state
}

/// The block's field and selection for the format bar: the block field in
/// block mode, the single field otherwise. The field's identity and the
/// session revision key the cached syntax tree.
fn format_context(editor: &EditorSession) -> Option<(&TextEdit, Range<usize>)> {
    if let Some(block) = editor.block_editor() {
        let index = editor.active_block().unwrap_or(0);
        let block = block.block(index)?;
        let (from, to) = block.edit.range();
        return Some((&block.edit, from..to));
    }
    let (from, to) = editor.edit.range();
    Some((&editor.edit, from..to))
}

/// A caret byte for a context query. A caret at the very end of the field has
/// to probe the last byte, which still belongs to the block it just left.
fn syntax_probe(caret: usize, len: usize) -> usize {
    if caret >= len { len.saturating_sub(1) } else { caret }
}

/// Applies a text transform to the editor selection, or to the whole line when
/// the selection is collapsed (OI-247). One undo step; false when nothing
/// changed.
pub fn run_text_transform(transform: TextTransform, edit: &mut TextEdit) -> bool {
    let text = edit.text.clone();
    let (from, to) = edit.range();
    let (from, to) = if from <= to { (from, to) } else { (to, from) };
    let len = text.len();
    let (from, to) = (from.min(len), to.min(len));
    match transform {
        TextTransform::TitleCase | TextTransform::Uppercase | TextTransform::Lowercase => {
            let (start, end) = if from == to { line_target(&text, from) } else { (from, to) };
            let source = &text[start..end];
            let changed = match transform {
                TextTransform::TitleCase => title_case(source),
                TextTransform::Uppercase => source.to_uppercase(),
                TextTransform::Lowercase => source.to_lowercase(),
                _ => unreachable!(),
            };
            if changed == source {
                return false;
            }
            let caret_end = start + changed.len();
            replace_edit_range(edit, start..end, &changed, start, caret_end, from != to)
        }
        TextTransform::SortLines
        | TextTransform::DedupeLines
        | TextTransform::ToggleTask
        | TextTransform::RenumberList => {
            let (start, end) = line_block(&text, from, to);
            if start >= end {
                return false;
            }
            let source = &text[start..end];
            let lines: Vec<&str> = source.split('\n').collect();
            let replaced = match transform {
                TextTransform::SortLines => {
                    let mut sorted = lines.clone();
                    sorted.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
                    sorted.join("\n")
                }
                TextTransform::DedupeLines => {
                    let mut seen = std::collections::HashSet::new();
                    let mut kept = Vec::new();
                    for line in lines {
                        if seen.insert(line) {
                            kept.push(line);
                        }
                    }
                    kept.join("\n")
                }
                TextTransform::ToggleTask => toggle_task_lines(&lines).unwrap_or_else(|| source.to_owned()),
                TextTransform::RenumberList => renumber_ordered_lines(&lines).unwrap_or_else(|| source.to_owned()),
                _ => unreachable!(),
            };
            if replaced == source {
                return false;
            }
            let caret_end = start + replaced.len();
            replace_edit_range(edit, start..end, &replaced, start, caret_end, true)
        }
    }
}

/// Replaces one range in a field as a single undo step and sets the selection.
fn replace_edit_range(
    edit: &mut TextEdit,
    range: Range<usize>,
    insert: &str,
    from: usize,
    to: usize,
    select: bool,
) -> bool {
    if edit.text.get(range.clone()) == Some(insert) {
        return false;
    }
    edit.undo_group(|edit| {
        edit.set_selection(range.start, range.end);
        edit.insert(insert);
        if select {
            edit.set_selection(from, to);
        } else {
            edit.set_caret(to);
        }
    });
    true
}

/// The whole line containing `byte`, excluding its newline.
fn line_target(text: &str, byte: usize) -> (usize, usize) {
    let byte = byte.min(text.len());
    let start = text[..byte].rfind('\n').map_or(0, |at| at + 1);
    let end = text[byte..].find('\n').map_or(text.len(), |at| byte + at);
    (start, end)
}

/// The full lines touched by `from..to` (expanded to line boundaries, without a
/// trailing newline after the last touched line).
fn line_block(text: &str, from: usize, to: usize) -> (usize, usize) {
    let len = text.len();
    let from = from.min(len);
    let to = to.min(len);
    if from == to {
        return line_target(text, from);
    }
    let start = text[..from].rfind('\n').map_or(0, |at| at + 1);
    let last_byte = if to > 0 && text.as_bytes().get(to - 1) == Some(&b'\n') { to - 1 } else { to };
    let last_byte = last_byte.min(len.saturating_sub(1));
    let end = text[last_byte..].find('\n').map_or(len, |at| last_byte + at);
    (start, end)
}

/// Title-cases each word, keeping apostrophes inside a word.
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word_start = true;
    for ch in text.chars() {
        if ch.is_alphabetic() {
            if word_start {
                out.extend(ch.to_uppercase());
                word_start = false;
            } else {
                out.extend(ch.to_lowercase());
            }
        } else {
            out.push(ch);
            if !((ch == '\'' || ch == '\u{2019}') && !word_start) {
                word_start = !ch.is_numeric();
            }
            if ch.is_numeric() {
                word_start = false;
            }
        }
    }
    out
}

/// Toggles task checkboxes on every line that has one; `None` when no line
/// changes.
fn toggle_task_lines(lines: &[&str]) -> Option<String> {
    let mut changed = false;
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(box_at) = task_box_at(line) {
            let mut bytes = line.as_bytes().to_vec();
            bytes[box_at] = if bytes[box_at] == b' ' { b'x' } else { b' ' };
            let replaced = String::from_utf8(bytes).ok()?;
            out.push(replaced);
            changed = true;
        } else {
            out.push((*line).to_owned());
        }
    }
    changed.then(|| out.join("\n"))
}

/// Byte index of the checkbox state character (` ` or `x`) in a task item.
fn task_box_at(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut at = 0usize;
    while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
        at += 1;
    }
    if at + 1 < bytes.len() && matches!(bytes[at], b'-' | b'*' | b'+') && bytes[at + 1] == b' ' {
        at += 2;
    } else {
        let digits = bytes[at..].iter().take_while(|byte| byte.is_ascii_digit()).count();
        if digits == 0
            || !matches!(bytes.get(at + digits), Some(b'.') | Some(b')'))
            || bytes.get(at + digits + 1) != Some(&b' ')
        {
            return None;
        }
        at += digits + 2;
    }
    if at + 3 < bytes.len()
        && bytes[at] == b'['
        && bytes[at + 2] == b']'
        && bytes[at + 3] == b' '
        && matches!(bytes[at + 1], b' ' | b'x' | b'X')
    {
        Some(at + 1)
    } else {
        None
    }
}

/// Renumbers consecutive ordered-list items, preserving indentation, delimiter
/// and each nesting level's starting number. `None` when no line changes.
fn renumber_ordered_lines(lines: &[&str]) -> Option<String> {
    let mut counters: Vec<(usize, u64)> = Vec::new();
    let mut out = Vec::with_capacity(lines.len());
    let mut changed = false;
    for line in lines {
        if line.trim().is_empty() {
            out.push((*line).to_owned());
            continue;
        }
        let Some((indent, digits_start, digits_end, number, delim)) = ordered_item(line) else {
            counters.clear();
            out.push((*line).to_owned());
            continue;
        };
        while counters.last().is_some_and(|(level, _)| *level > indent) {
            counters.pop();
        }
        let expected = match counters.last_mut() {
            Some((level, next)) if *level == indent => {
                let value = *next;
                *next += 1;
                value
            }
            _ => {
                counters.push((indent, number + 1));
                number
            }
        };
        let _ = delim;
        let replaced = format!("{}{}{}", &line[..digits_start], expected, &line[digits_end..]);
        if replaced != *line {
            changed = true;
        }
        out.push(replaced);
    }
    changed.then(|| out.join("\n"))
}

/// `(indent, digits_start, digits_end, number, delimiter)` of an ordered list
/// item line.
fn ordered_item(line: &str) -> Option<(usize, usize, usize, u64, u8)> {
    let bytes = line.as_bytes();
    let mut at = 0usize;
    while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
        at += 1;
    }
    let digits_start = at;
    while at < bytes.len() && bytes[at].is_ascii_digit() {
        at += 1;
    }
    if at == digits_start {
        return None;
    }
    let digits_end = at;
    let delim = *bytes.get(at)?;
    if !matches!(delim, b'.' | b')') || bytes.get(at + 1) != Some(&b' ') {
        return None;
    }
    let number = line[digits_start..digits_end].parse::<u64>().ok()?;
    Some((digits_start, digits_start, digits_end, number.max(1), delim))
}

/// Runs one format action on a field.
pub fn run_format(action: FormatAction, edit: &mut TextEdit) -> bool {
    match action {
        FormatAction::Wrap(marker) => toggle_wrap(edit, marker),
        FormatAction::Heading(level) => set_heading(edit, level),
        FormatAction::Prefix(kind) => toggle_line_prefix(edit, kind),
        FormatAction::Link => insert_link(edit),
        FormatAction::Block(kind) => kind.insert(edit),
        FormatAction::Comment => toggle_comment(edit),
        FormatAction::MoveLineUp => move_line_up(edit),
        FormatAction::MoveLineDown => move_line_down(edit),
        FormatAction::DuplicateLine => duplicate_line(edit),
        FormatAction::DeleteLine => delete_line(edit),
        FormatAction::SelectLine => select_line(edit),
    }
}

impl WindowState {
    /// The `on_edit` accessor for the find bar's fields.
    pub(crate) fn active_find_edit(&mut self, field: FindField) -> &mut TextEdit {
        let active = self.active;
        if let Some(tab) = self.tabs.get_mut(active) {
            return match field {
                FindField::Query => &mut tab.view.find_bar.query,
                FindField::Replace => &mut tab.view.find_bar.replace,
            };
        }
        &mut self.editor.scratch
    }

    /// The `on_edit` accessor for the go-to-line field.
    pub(crate) fn active_goto_edit(&mut self) -> &mut TextEdit {
        if let Some(goto) = self.editor.goto_line.as_mut() {
            return &mut goto.input;
        }
        &mut self.editor.scratch
    }

    /// The format bar's open dropdown menu (E-22).
    pub fn format_menu(&self) -> Option<FormatMenu> {
        self.editor.format_menu
    }

    /// Toggles a format-bar menu, as its trigger button does.
    pub(crate) fn toggle_format_menu(&mut self, menu: FormatMenu) {
        self.editor.format_menu = (self.editor.format_menu != Some(menu)).then_some(menu);
    }

    /// Closes a format-bar menu: an outside press, Escape or a chosen row.
    pub(crate) fn close_format_menu(&mut self) {
        self.editor.format_menu = None;
    }

    /// Runs one menu row and closes the menu. False when the command could not
    /// run (no editor, no selection, nothing to toggle).
    pub(crate) fn run_format_menu_row(&mut self, row: FormatMenuRow, tx: &mut Tx) -> bool {
        self.editor.format_menu = None;
        if let Some(command) = row.command() {
            return self.run_command(command, tx);
        }
        if row == FormatMenuRow::Spellcheck {
            let on = self.shared().prefs().editor.spellcheck;
            self.set_spellcheck(!on);
            return true;
        }
        false
    }

    /// Opens (or refocuses) the find bar. `Ctrl+F` shows the find row only;
    /// `Ctrl+H` adds the replace row (E-20).
    pub(crate) fn open_find(&mut self, with_replace: bool, tx: &mut Tx) {
        if self.active_tab().is_none_or(|tab| tab.view.mode != Mode::Editor) {
            return;
        }
        self.hide_narrow_preview();
        let mut seed: Option<String> = None;
        if let Some(tab) = self.active_tab_mut()
            && let Some(editor) = tab.view.editor.as_mut()
        {
            editor.find.replace_open = with_replace;
            if !tab.view.find_bar.open {
                let selection = editor.selection();
                let selected = editor.text().get(selection.clone()).unwrap_or("").to_owned();
                if !selected.is_empty() && !selected.contains('\n') {
                    seed = Some(selected);
                }
                tab.view.find_bar.anchor = selection.start;
                if tab.view.find_bar.query.text != editor.find.query {
                    tab.view.find_bar.query.replace_text(editor.find.query.clone());
                }
                if tab.view.find_bar.replace.text != editor.find.replace {
                    tab.view.find_bar.replace.replace_text(editor.find.replace.clone());
                }
                tab.view.find_bar.open = true;
                tab.view.find_bar.query.set_selection(0, tab.view.find_bar.query.text.len());
            }
            if let Some(seed) = seed {
                tab.view.find_bar.query.replace_text(seed);
                tab.view.find_bar.query.set_selection(0, tab.view.find_bar.query.text.len());
                editor.find.query = tab.view.find_bar.query.text.clone();
            }
        }
        self.refresh_find_from_anchor();
        self.focus_find_field(with_replace, tx);
    }

    /// `Ctrl+F`/`Ctrl+H` focus: the replacement first iff it is visible and the
    /// query already has text, as the original does.
    pub(crate) fn focus_find_field(&mut self, with_replace: bool, tx: &mut Tx) {
        let replace_first = with_replace
            && self.active_tab().is_some_and(|tab| tab.view.find_bar.open && !tab.view.find_bar.query.text.is_empty());
        if replace_first {
            tx.focus(FIND_REPLACE_KEY, false);
        } else {
            tx.focus(FIND_QUERY_KEY, false);
        }
    }

    /// Closes the bar and returns the keyboard to the source field.
    pub(crate) fn close_find(&mut self, tx: &mut Tx) {
        if let Some(tab) = self.active_tab_mut() {
            tab.view.find_bar.open = false;
        }
        self.focus_editor_field(tx);
    }

    /// The find bar's query changed: mirror it into the session and pick the
    /// first match at or after where the bar opened.
    pub(crate) fn find_query_changed(&mut self) {
        let Some(tab) = self.active_tab_mut() else { return };
        let Some(editor) = tab.view.editor.as_mut() else { return };
        editor.find.query = tab.view.find_bar.query.text.clone();
        if editor.find.query.is_empty() {
            editor.find.matches.clear();
            editor.find.current = 0;
            return;
        }
        self.refresh_find_from_anchor();
    }

    /// The replace field changed.
    pub(crate) fn find_replace_changed(&mut self) {
        let Some(tab) = self.active_tab_mut() else { return };
        let Some(editor) = tab.view.editor.as_mut() else { return };
        editor.find.replace = tab.view.find_bar.replace.text.clone();
    }

    /// Recomputes the hits and selects the first one from the bar's anchor.
    pub(crate) fn refresh_find_from_anchor(&mut self) {
        let Some(tab) = self.active_tab_mut() else { return };
        let Some(editor) = tab.view.editor.as_mut() else { return };
        if editor.find.query.is_empty() {
            editor.find.matches.clear();
            editor.find.current = 0;
            return;
        }
        editor.refresh_find();
        if editor.find.matches.is_empty() {
            return;
        }
        let anchor = tab.view.find_bar.anchor;
        let index = editor.find.matches.iter().position(|hit| hit.source.start >= anchor).unwrap_or(0);
        editor.find.current = index;
        let range = editor.find.matches[index].source.clone();
        editor.set_selection(range);
    }

    /// Recomputes hits after a source edit without moving the user's caret.
    pub(crate) fn refresh_find_hits(&mut self) {
        let Some(tab) = self.active_tab_mut() else { return };
        let Some(editor) = tab.view.editor.as_mut() else { return };
        if editor.find.query.is_empty() {
            editor.find.matches.clear();
            editor.find.current = 0;
            return;
        }
        editor.refresh_find();
    }

    /// Sets the query from the app (scene, test, palette).
    pub(crate) fn set_find_query(&mut self, query: &str) {
        if let Some(tab) = self.active_tab_mut() {
            tab.view.find_bar.query.replace_text(query);
            if let Some(editor) = tab.view.editor.as_mut() {
                editor.find.query = query.to_owned();
            }
        }
        self.refresh_find_from_anchor();
    }

    /// Sets the replacement from the app.
    pub(crate) fn set_find_replace(&mut self, replace: &str) {
        if let Some(tab) = self.active_tab_mut() {
            tab.view.find_bar.replace.replace_text(replace);
        }
        self.find_replace_changed();
    }

    /// `Enter`/F3 in the find bar and the source: next match, wrapping.
    pub(crate) fn find_next_cmd(&mut self, tx: &mut Tx) {
        if !self.find_bar_visible() {
            self.show_find_bar(false);
        }
        let stepped = {
            let Some(tab) = self.active_tab_mut() else { return };
            let Some(editor) = tab.view.editor.as_mut() else { return };
            if editor.find.query.is_empty() { false } else { editor.find_next() }
        };
        if stepped {
            self.focus_editor_field(tx);
            self.scroll_to_editor_selection(tx);
        }
    }

    /// `Shift+Enter`/Shift+F3: previous match, wrapping.
    pub(crate) fn find_prev_cmd(&mut self, tx: &mut Tx) {
        if !self.find_bar_visible() {
            self.show_find_bar(false);
        }
        let stepped = {
            let Some(tab) = self.active_tab_mut() else { return };
            let Some(editor) = tab.view.editor.as_mut() else { return };
            if editor.find.query.is_empty() { false } else { editor.find_prev() }
        };
        if stepped {
            self.focus_editor_field(tx);
            self.scroll_to_editor_selection(tx);
        }
    }

    /// Shows the bar, keeping the session's query.
    fn show_find_bar(&mut self, with_replace: bool) {
        self.hide_narrow_preview();
        let Some(tab) = self.active_tab_mut() else { return };
        let Some(editor) = tab.view.editor.as_mut() else { return };
        tab.view.find_bar.open = true;
        tab.view.find_bar.anchor = editor.selection().start;
        if tab.view.find_bar.query.text != editor.find.query {
            tab.view.find_bar.query.replace_text(editor.find.query.clone());
        }
        if tab.view.find_bar.replace.text != editor.find.replace {
            tab.view.find_bar.replace.replace_text(editor.find.replace.clone());
        }
        editor.find.replace_open = with_replace;
    }

    /// The bar is open on the active tab.
    pub fn find_bar_visible(&self) -> bool {
        self.active_tab().is_some_and(|tab| tab.view.find_bar.open)
    }

    /// Replaces the current match and advances; one undo step.
    pub(crate) fn replace_current_cmd(&mut self, tx: &mut Tx) {
        let replaced = {
            let Some(tab) = self.active_tab_mut() else { return };
            let Some(editor) = tab.view.editor.as_mut() else { return };
            editor.replace_current()
        };
        if replaced {
            self.focus_editor_field(tx);
            self.editor_changed();
            self.scroll_to_editor_selection(tx);
        }
    }

    /// Replaces every hit in one undo group.
    pub(crate) fn replace_all_cmd(&mut self) {
        let count = {
            let Some(tab) = self.active_tab_mut() else { return };
            let Some(editor) = tab.view.editor.as_mut() else { return };
            editor.replace_all_matches()
        };
        if count > 0 {
            self.editor_changed();
            let message = lmdv_i18n::t!("cm.replacedMatches").replace('$', &count.to_string());
            self.notice(message);
        } else {
            self.notice(lmdv_i18n::t!("pane.noMatches"));
        }
    }

    /// Toggles one of the find bar's three options and refreshes the hits.
    pub(crate) fn toggle_find_case(&mut self) {
        if let Some(tab) = self.active_tab_mut()
            && let Some(editor) = tab.view.editor.as_mut()
        {
            editor.find.case_sensitive = !editor.find.case_sensitive;
        }
        self.refresh_find_from_anchor();
    }

    pub(crate) fn toggle_find_whole_word(&mut self) {
        if let Some(tab) = self.active_tab_mut()
            && let Some(editor) = tab.view.editor.as_mut()
        {
            editor.find.whole_word = !editor.find.whole_word;
        }
        self.refresh_find_from_anchor();
    }

    pub(crate) fn toggle_find_regex(&mut self) {
        if let Some(tab) = self.active_tab_mut()
            && let Some(editor) = tab.view.editor.as_mut()
        {
            editor.find.regex = !editor.find.regex;
        }
        self.refresh_find_from_anchor();
    }

    /// The regex compile error for the bar, if any.
    pub fn find_error(&self) -> Option<String> {
        self.active_tab().and_then(|tab| tab.view.editor.as_ref()).and_then(EditorSession::find_error)
    }

    /// The current match count and index for the bar.
    pub fn find_count(&self) -> (usize, usize) {
        self.active_tab()
            .and_then(|tab| tab.view.editor.as_ref())
            .map_or((0, 0), |editor| (editor.find.matches.len(), editor.find.current))
    }

    /// Scrolls the source viewport so the selection's line is visible. Rune
    /// fields only follow the caret while focused, so the find bar scrolls the
    /// viewport itself. In block mode it reveals the active block's row, which
    /// may not be mounted yet.
    pub(crate) fn scroll_to_editor_selection(&mut self, tx: &mut Tx) {
        let Some(tab) = self.active_tab() else { return };
        let Some(editor) = tab.view.editor.as_ref() else { return };
        if editor.block_mode_active() {
            if let Some(index) = editor.active_block() {
                tx.scroll_into_view(crate::block_ui::block_field_key(index));
            }
            return;
        }
        let byte = editor.selection().start;
        let text = editor.text();
        let line = text[..byte.min(text.len())].bytes().filter(|&byte| byte == b'\n').count();
        let y = (line as f32 * self.editor_metrics().line_height - 80.0).max(0.0);
        tx.scroll_to_y(SOURCE_SCROLL_KEY, y);
    }

    /// E-15(c): reveals a pending line target in the source pane when its tab
    /// is the one in front and editing. The target itself is consumed by the
    /// reader's own `apply_line_target`.
    pub(crate) fn poll_line_reveal(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self.editor.line_reveal else { return false };
        if self.active_tab().map(|tab| tab.id) != Some(id) {
            return false;
        }
        self.editor.line_reveal = None;
        if self.active_tab().is_some_and(|tab| tab.view.mode == Mode::Editor && tab.view.editor.is_some()) {
            self.scroll_to_editor_selection(tx);
            return true;
        }
        false
    }

    /// The source field's metrics at the current reading size (E-37).
    pub(crate) fn editor_metrics(&self) -> EditorMetrics {
        EditorMetrics::for_reader(self.shared().prefs().reader.size)
    }

    /// `Ctrl+D` (E-29): select the word under the caret, then add a selection
    /// on each following occurrence. Rune owns the caret set, the edits across
    /// carets and the painting; lmdv only forwards the key and reveals the
    /// primary selection. The first press is a selection-only change, so it is
    /// not an undo step and does not dirty the document.
    pub(crate) fn select_next_occurrence_cmd(&mut self, tx: &mut Tx) -> bool {
        let found = {
            let Some(editor) = self.active_tab_mut().and_then(|tab| tab.view.editor.as_mut()) else { return false };
            let apply = |edit: &mut TextEdit| edit.add_next_occurrence();
            if editor.block_mode_active() {
                let Some(index) = editor.active_block() else { return false };
                editor.block_editor_mut().and_then(|blocks| blocks.block_mut(index)).is_some_and(apply)
            } else {
                apply(&mut editor.edit)
            }
        };
        if found {
            self.scroll_to_editor_selection(tx);
            tx.instant();
        }
        found
    }

    /// `Ctrl+Alt+↑/↓` (E-29): add a caret one visual line above/below the edge
    /// caret. No text changes, so nothing is journalled or committed; Rune
    /// paints the secondary caret and applies later typing/backspace/undo at
    /// every caret. `None` uses Rune's logical newline-column step, which is
    /// exact for unwrapped source lines.
    pub(crate) fn add_caret_cmd(&mut self, down: bool, tx: &mut Tx) -> bool {
        let changed = {
            let Some(editor) = self.active_tab_mut().and_then(|tab| tab.view.editor.as_mut()) else { return false };
            let apply = |edit: &mut TextEdit| {
                if down { edit.add_caret_below(None) } else { edit.add_caret_above(None) }
            };
            if editor.block_mode_active() {
                let Some(index) = editor.active_block() else { return false };
                editor.block_editor_mut().and_then(|blocks| blocks.block_mut(index)).is_some_and(apply)
            } else {
                apply(&mut editor.edit)
            }
        };
        if changed {
            tx.instant();
        }
        changed
    }

    /// The lmdv-spelled word at a field byte offset, as a field-local range and
    /// its text. Rune's spell checker is a stub on Linux, so the field menu's
    /// [`rune::FieldMenuContext::misspelled_word`] is empty; the worker-checked
    /// ranges in [`crate::editor::SpellCheck`] (whole-source bytes) are the
    /// source of truth. Returns `None` for a stale revision or a correct word.
    ///
    /// Wired by view.rs' `El::field_menu` hook; the `allow` keeps the crate
    fn spell_menu_word_at(&self, byte: usize) -> Option<(usize, usize, String)> {
        let tab = self.active_tab()?;
        let editor = tab.view.editor.as_ref()?;
        let check = self.editor.spell.check_for(tab.id)?;
        if check.revision != editor.revision() {
            return None;
        }
        let (field_text, base) = if editor.block_mode_active() {
            let index = editor.active_block()?;
            let block = editor.block_editor()?.block(index)?;
            (block.edit.text.as_str(), block.range.start)
        } else {
            (editor.text(), 0)
        };
        let target = base + byte;
        let range = check.ranges.iter().find(|range| range.start <= target && target <= range.end)?;
        let start = range.start.checked_sub(base)?;
        let end = range.end.checked_sub(base)?;
        Some((start, end, field_text.get(start..end)?.to_owned()))
    }

    /// Appends lmdv's Hunspell suggestions to Rune's built-in field menu,
    /// keeping Cut/Copy/Paste/Select All and any suggestions Rune already
    /// supplied. `at` is the field byte offset under the secondary press (or
    /// the caret for a keyboard menu). The ids are `lmdv-suggest-{n}` so Rune
    /// routes their picks to [`Self::pick_spell_field_menu`] instead of its own
    /// built-ins.
    ///
    /// The view wires `El::field_menu` as:
    /// `|state, ctx, menu| state.build_spell_field_menu(ctx.hit_offset().unwrap_or(ctx.caret()), menu)`
    /// and the pick closure passes the same offset.
    pub(crate) fn build_spell_field_menu(&self, at: usize, menu: rune::PopupMenu) -> rune::PopupMenu {
        if !self.shared().prefs().editor.spellcheck {
            return menu;
        }
        let Some(dictionary) = self.shared().spell_dictionary() else { return menu };
        let Some((_, _, word)) = self.spell_menu_word_at(at) else { return menu };
        let suggestions = dictionary.suggest(&word);
        if suggestions.is_empty() {
            return menu;
        }
        menu.separator().items(
            suggestions
                .into_iter()
                .enumerate()
                .map(|(n, suggestion)| rune::PopupItem::new(format!("lmdv-suggest-{n}"), suggestion)),
        )
    }

    /// Replaces the misspelled word at `at` with the picked lmdv suggestion as
    /// one undo step, then syncs the shared document. Returns whether the id
    /// was one of ours.
    pub(crate) fn pick_spell_field_menu(&mut self, id: &str, at: usize, tx: &mut Tx) -> bool {
        let Some(n) = id.strip_prefix("lmdv-suggest-").and_then(|n| n.parse::<usize>().ok()) else {
            return false;
        };
        let Some(dictionary) = self.shared().spell_dictionary() else { return true };
        let Some((start, end, word)) = self.spell_menu_word_at(at) else { return true };
        let Some(suggestion) = dictionary.suggest(&word).into_iter().nth(n) else { return true };
        let replace = |edit: &mut TextEdit| {
            edit.set_selection(start, end);
            edit.paste(&suggestion);
        };
        let changed = {
            let Some(editor) = self.active_tab_mut().and_then(|tab| tab.view.editor.as_mut()) else { return true };
            if editor.block_mode_active() {
                let Some(index) = editor.active_block() else { return true };
                editor.apply_block(index, lmdv_edit::BlockEditKind::Discrete, replace).is_some()
            } else {
                replace(&mut editor.edit);
                true
            }
        };
        if changed {
            self.editor_changed();
        }
        tx.instant();
        true
    }

    /// Applies one text transform (OI-247) and syncs the document.
    pub(crate) fn apply_text_transform(&mut self, transform: TextTransform) -> bool {
        let Some(tab) = self.active_tab_mut() else { return false };
        let Some(editor) = tab.view.editor.as_mut() else { return false };
        let changed = if editor.block_mode_active() {
            let Some(index) = editor.active_block() else { return false };
            editor
                .apply_block(index, BlockEditKind::Discrete, |edit| run_text_transform(transform, edit))
                .unwrap_or(false)
        } else {
            run_text_transform(transform, &mut editor.edit)
        };
        if changed {
            self.editor_changed();
        }
        changed
    }

    /// Extracts the editor selection (or current line) into a new untitled
    /// document (OI-247), replacing it with a `[[wiki]]` link when the source is
    /// file-backed. The source edit goes through the normal edit/undo path.
    pub(crate) fn extract_selection_to_new_document(&mut self, tx: &mut Tx) -> bool {
        let (range, selected, file_backed) = {
            let Some(tab) = self.active_tab() else { return false };
            if tab.view.mode != Mode::Editor {
                return false;
            }
            let Some(editor) = tab.view.editor.as_ref() else { return false };
            let text = editor.text();
            let selection = editor.selection();
            let range = if selection.is_empty() {
                let (start, end) = line_target(text, selection.start);
                start..end
            } else {
                selection
            };
            let selected = text.get(range.clone()).unwrap_or("").to_owned();
            let file_backed = tab.document().is_some_and(|doc| doc.key.borrow().path().is_some());
            (range, selected, file_backed)
        };
        if selected.trim().is_empty() {
            self.notice(lmdv_i18n::t!("extract.empty"));
            return false;
        }
        let title = extracted_title(&selected);
        if file_backed {
            let replacement = format!("[[{}]]", title.replace(['[', ']'], ""));
            let changed = {
                let Some(tab) = self.active_tab_mut() else { return false };
                let Some(editor) = tab.view.editor.as_mut() else { return false };
                let caret = range.start + replacement.len();
                if editor.block_mode_active() {
                    let changed = editor.replace_range(range.clone(), &replacement);
                    if changed {
                        editor.set_selection(caret..caret);
                    }
                    changed
                } else {
                    let len = editor.edit.text.len();
                    let start = range.start.min(len);
                    let end = range.end.min(len);
                    if editor.edit.text.get(start..end) == Some(replacement.as_str()) {
                        false
                    } else {
                        editor.edit.undo_group(|edit| {
                            edit.set_selection(start, end);
                            edit.insert(&replacement);
                            edit.set_selection(caret, caret);
                        });
                        editor.edit.break_history_group();
                        true
                    }
                }
            };
            if changed {
                self.editor_changed();
            }
        }
        self.open_synthetic(&title, &selected);
        let _ = tx;
        self.notice(lmdv_i18n::t!("extract.done"));
        true
    }

    /// Applies one format action and syncs the document.
    pub(crate) fn apply_format(&mut self, action: FormatAction) -> bool {
        let Some(tab) = self.active_tab_mut() else { return false };
        let Some(editor) = tab.view.editor.as_mut() else { return false };
        let changed = if editor.block_mode_active() {
            // Only the block the user is in: never silently reformat block 0.
            let Some(index) = editor.active_block() else { return false };
            editor.apply_block(index, BlockEditKind::Discrete, |edit| run_format(action, edit)).unwrap_or(false)
        } else {
            run_format(action, &mut editor.edit)
        };
        if changed {
            self.editor_changed();
        }
        changed
    }

    /// Recomputes the `/` menu from the caret and text; called after edits.
    pub(crate) fn refresh_slash_menu(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        let Some(editor) = tab.view.editor.as_ref() else { return };
        let selection = editor.selection();
        let found = if selection.is_empty() {
            let text = editor.text();
            let context = cached_markdown_context(editor.revision(), text, selection.end);
            slash_query_at_in(text, selection.end, &context)
        } else {
            None
        };
        let Some((start, query)) = found else {
            if let Some(tab) = self.active_tab_mut() {
                tab.view.slash_menu = SlashMenu::default();
            }
            return;
        };
        let items = slash_items(&query);
        let Some(tab) = self.active_tab_mut() else { return };
        if !tab.view.slash_menu.open || tab.view.slash_menu.start != start {
            tab.view.slash_menu = SlashMenu { open: true, start, query, selected: 0 };
        } else {
            tab.view.slash_menu.query = query;
            tab.view.slash_menu.selected = tab.view.slash_menu.selected.min(items.len().saturating_sub(1));
            if items.is_empty() {
                tab.view.slash_menu.open = false;
            }
        }
        if tab.view.slash_menu.open {
            tab.view.wiki_menu = WikiMenu::default();
        }
    }

    /// Recomputes the `[[` wiki-link menu from the caret and text, using the
    /// file browser's existing folder listing (OI-248). Called after edits.
    pub(crate) fn refresh_wiki_menu(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        let Some(editor) = tab.view.editor.as_ref() else { return };
        let selection = editor.selection();
        let found = if selection.is_empty() {
            let text = editor.text();
            let context = cached_markdown_context(editor.revision(), text, selection.end);
            wiki_query_at_in(text, selection.end, &context)
        } else {
            None
        };
        let Some((start, query)) = found else {
            if let Some(tab) = self.active_tab_mut() {
                tab.view.wiki_menu = WikiMenu::default();
            }
            return;
        };
        let items = self.wiki_suggestions(&query);
        let Some(tab) = self.active_tab_mut() else { return };
        if !tab.view.wiki_menu.open || tab.view.wiki_menu.start != start {
            tab.view.wiki_menu = WikiMenu { open: !items.is_empty(), start, query, selected: 0, items };
        } else {
            tab.view.wiki_menu.query = query;
            tab.view.wiki_menu.items = items;
            tab.view.wiki_menu.open = !tab.view.wiki_menu.items.is_empty();
            tab.view.wiki_menu.selected =
                tab.view.wiki_menu.selected.min(tab.view.wiki_menu.items.len().saturating_sub(1));
        }
        if tab.view.wiki_menu.open {
            tab.view.slash_menu = SlashMenu::default();
        }
    }

    /// Fuzzy file-stem suggestions from the browser's cached folder listing.
    fn wiki_suggestions(&self, query: &str) -> Vec<WikiItem> {
        let folder = query.trim();
        let words = if folder.is_empty() { Vec::new() } else { crate::fuzzy::words(folder) };
        let Some(listing) = self.browser.listing.as_ref() else { return Vec::new() };
        let mut seen = std::collections::BTreeSet::new();
        let mut ranked: Vec<(f64, usize, WikiItem)> = Vec::new();
        for (order, file) in listing.files().enumerate() {
            let stem = std::path::Path::new(&file.name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|stem| !stem.is_empty())
                .unwrap_or(file.name.as_str());
            if !seen.insert(stem.to_lowercase()) {
                continue;
            }
            let score = if words.is_empty() {
                0.0
            } else {
                let target = crate::fuzzy::target(stem, None);
                match crate::fuzzy::score(&words, &target) {
                    Some(found) => found.score,
                    None => continue,
                }
            };
            let detail = crate::palette::folder_detail(&file.path, self.browser.root.as_deref());
            ranked.push((score, order, WikiItem { name: stem.to_owned(), detail }));
        }
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        ranked.into_iter().take(WIKI_SUGGEST_MAX).map(|(_, _, item)| item).collect()
    }

    /// The wiki-link menu is open on the active tab.
    pub fn wiki_menu(&self) -> Option<&WikiMenu> {
        self.active_tab().map(|tab| &tab.view.wiki_menu).filter(|menu| menu.open)
    }

    /// Moves the wiki-link menu's highlight, wrapping.
    pub(crate) fn move_wiki_selection(&mut self, delta: isize) {
        let Some(tab) = self.active_tab_mut() else { return };
        let count = tab.view.wiki_menu.items.len();
        if count == 0 {
            return;
        }
        let selected = tab.view.wiki_menu.selected as isize + delta;
        tab.view.wiki_menu.selected = selected.rem_euclid(count as isize) as usize;
    }

    /// Closes the wiki-link menu.
    pub(crate) fn close_wiki_menu(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.view.wiki_menu = WikiMenu::default();
        }
    }

    /// Keys the wiki-link menu owns while open: arrows move, Enter inserts
    /// `[[name]]`, Escape closes. Returning true keeps them out of the field.
    pub(crate) fn wiki_menu_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.wiki_menu().is_none() {
            return false;
        }
        match event.key {
            Key::Escape => {
                self.close_wiki_menu();
                true
            }
            Key::Enter if !event.mods.ctrl && !event.mods.alt && !event.mods.shift => {
                self.submit_wiki_menu(tx);
                true
            }
            Key::Up => {
                self.move_wiki_selection(-1);
                true
            }
            Key::Down => {
                self.move_wiki_selection(1);
                true
            }
            _ => false,
        }
    }

    /// Inserts the highlighted suggestion, replacing `[[query` with `[[name]]`
    /// in one undo step.
    pub(crate) fn submit_wiki_menu(&mut self, tx: &mut Tx) {
        let Some(tab) = self.active_tab() else { return };
        let menu = tab.view.wiki_menu.clone();
        if !menu.open {
            return;
        }
        let Some(item) = menu.items.get(menu.selected).cloned() else {
            self.close_wiki_menu();
            return;
        };
        let range = menu.start..menu.start + 2 + menu.query.len();
        let replacement = format!("[[{}]]", item.name);
        let caret = range.start + replacement.len();
        let changed = {
            let Some(tab) = self.active_tab_mut() else { return };
            let Some(editor) = tab.view.editor.as_mut() else { return };
            if editor.block_mode_active() {
                let changed = editor.replace_range(range.clone(), &replacement);
                if changed {
                    editor.set_selection(caret..caret);
                }
                changed
            } else {
                let len = editor.edit.text.len();
                let start = range.start.min(len);
                let end = range.end.min(len);
                editor.edit.undo_group(|edit| {
                    edit.set_selection(start, end);
                    edit.insert(&replacement);
                    edit.set_selection(caret, caret);
                });
                editor.note_edit();
                true
            }
        };
        if changed {
            self.editor_changed();
        }
        self.close_wiki_menu();
        self.focus_editor_field(tx);
    }

    /// A wiki-link suggestion clicked with the pointer.
    pub(crate) fn pick_wiki_item(&mut self, index: usize, tx: &mut Tx) {
        if let Some(tab) = self.active_tab_mut() {
            tab.view.wiki_menu.selected = index;
        }
        self.submit_wiki_menu(tx);
    }

    /// The `/` menu is open on the active tab.
    pub fn slash_menu(&self) -> Option<&SlashMenu> {
        self.active_tab().map(|tab| &tab.view.slash_menu).filter(|menu| menu.open)
    }

    /// The filtered rows the menu draws.
    pub fn slash_items(&self) -> Vec<SlashItem> {
        self.slash_menu().map(|menu| slash_items(&menu.query)).unwrap_or_default()
    }

    /// Moves the menu's highlight.
    pub(crate) fn move_slash_selection(&mut self, delta: isize) {
        let count = self.slash_items().len();
        if count == 0 {
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            let selected = tab.view.slash_menu.selected as isize + delta;
            let selected = selected.rem_euclid(count as isize) as usize;
            tab.view.slash_menu.selected = selected;
        }
    }

    /// Closes the `/` menu.
    pub(crate) fn close_slash_menu(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.view.slash_menu = SlashMenu::default();
        }
    }

    /// Runs the highlighted `/` row: replaces `/query` and inserts the block.
    /// The caret lands after the inserted text.
    ///
    /// Both changes are computed on a scratch field and applied as one
    /// replacement, so a single undo restores the line exactly as it was
    /// (OI-082, E-28).
    pub(crate) fn submit_slash_menu(&mut self, tx: &mut Tx) {
        let Some((range, selected)) =
            self.slash_menu().map(|menu| (menu.start..menu.start + 1 + menu.query.len(), menu.selected))
        else {
            return;
        };
        let items = self.slash_items();
        let Some(item) = items.get(selected).cloned() else { return };
        let Some(action) = SLASH_ACTIONS.iter().copied().find(|action| action.command_id() == item.command) else {
            return;
        };
        let (before, after) = {
            let Some(editor) = self.active_tab().and_then(|tab| tab.view.editor.as_ref()) else { return };
            let before = editor.text().to_owned();
            let end = range.end.min(before.len());
            let start = range.start.min(end);
            let mut scratch = TextEdit::new(before.clone());
            scratch.set_selection(start, end);
            scratch.insert("");
            run_format(action, &mut scratch);
            (before, scratch.text.clone())
        };
        if before == after {
            self.close_slash_menu();
            self.focus_editor_field(tx);
            return;
        }
        let (_, _, caret) = crate::editor::change_range(&before, &after);
        let caret = caret.min(after.len());
        let changed = {
            let Some(editor) = self.active_tab_mut().and_then(|tab| tab.view.editor.as_mut()) else { return };
            if editor.block_mode_active() {
                // The block journal rebuilds the layout as one structural step.
                editor.replace_range(0..before.len(), &after)
            } else {
                // One Rune undo group: the `/query` deletion and the template
                // are a single step, and undo restores the caret that was
                // typing the query (not a whole-buffer selection).
                let start = range.start.min(before.len());
                let end = range.end.min(before.len());
                editor.edit.undo_group(|edit| {
                    edit.set_selection(start, end);
                    edit.insert("");
                    run_format(action, edit);
                });
                editor.note_edit();
                true
            }
        };
        if !changed {
            return;
        }
        if let Some(editor) = self.active_tab_mut().and_then(|tab| tab.view.editor.as_mut()) {
            editor.set_selection(caret..caret);
        }
        self.close_slash_menu();
        self.editor_changed();
        self.focus_editor_field(tx);
    }

    /// The `/` menu row clicked with the pointer.
    pub(crate) fn pick_slash_item(&mut self, index: usize, tx: &mut Tx) {
        if let Some(tab) = self.active_tab_mut() {
            tab.view.slash_menu.selected = index;
        }
        self.submit_slash_menu(tx);
    }

    /// Opens the go-to-line prompt with the current line filled in.
    pub(crate) fn open_goto_line(&mut self, tx: &mut Tx) {
        if self.active_tab().is_none_or(|tab| tab.view.mode != Mode::Editor) {
            return;
        }
        let line = self.current_editor_line() + 1;
        self.hide_narrow_preview();
        self.editor.goto_line = Some(GotoLine { input: TextEdit::new(line.to_string()), error: None });
        tx.focus(GOTO_FIELD_KEY, false);
    }

    fn current_editor_line(&self) -> usize {
        let Some(editor) = self.active_tab().and_then(|tab| tab.view.editor.as_ref()) else { return 0 };
        let byte = editor.selection().start;
        let text = editor.text();
        text[..byte.min(text.len())].bytes().filter(|&byte| byte == b'\n').count()
    }

    /// Closes the prompt without moving the caret.
    pub(crate) fn cancel_goto_line(&mut self) {
        self.editor.goto_line = None;
    }

    /// Applies the go-to-line field (E-31). Plain numbers are checked against
    /// the session's line count; `+N`, `-N`, percentages and `line:col` reach
    /// [`lmdv_edit::format::goto_line`]'s own grammar.
    pub(crate) fn submit_goto_line(&mut self, tx: &mut Tx) {
        let Some(prompt) = self.editor.goto_line.as_ref() else { return };
        let spec = prompt.input.text.trim().to_owned();
        if spec.is_empty() {
            self.editor.goto_line = None;
            self.focus_editor_field(tx);
            return;
        }
        let line_count =
            self.active_tab().and_then(|tab| tab.view.editor.as_ref()).map_or(1, |editor| editor.line_count());
        if let Some(number) = plain_line_number(&spec)
            && (number == 0 || number > line_count)
        {
            if let Some(prompt) = self.editor.goto_line.as_mut() {
                prompt.error = Some(lmdv_i18n::t!("goto.pastEnd", "n" => number, "total" => line_count));
            }
            return;
        }
        let reached = {
            let Some(tab) = self.active_tab_mut() else { return };
            let Some(editor) = tab.view.editor.as_mut() else { return };
            if editor.block_mode_active() { goto_block_line(editor, &spec) } else { goto_line(&mut editor.edit, &spec) }
        };
        match reached {
            Some(_) => {
                self.editor.goto_line = None;
                self.scroll_to_editor_selection(tx);
                self.focus_editor_field(tx);
            }
            None => {
                if let Some(prompt) = self.editor.goto_line.as_mut() {
                    prompt.error = Some(lmdv_i18n::t!("goto.invalid").to_owned());
                }
            }
        }
    }

    /// Handles the find bar's keys before the field editor. `Esc` closes and
    /// returns focus to the source; `Enter`/`F3` step; `Ctrl+F`/`Ctrl+H` switch
    /// face.
    pub(crate) fn find_key(&mut self, field: FindField, event: &KeyEvent, tx: &mut Tx) -> bool {
        match event.key {
            Key::Escape => {
                self.close_find(tx);
                return true;
            }
            Key::Enter => {
                if field == FindField::Replace && !event.mods.shift {
                    self.replace_current_cmd(tx);
                } else if event.mods.shift {
                    self.find_prev_cmd(tx);
                } else {
                    self.find_next_cmd(tx);
                }
                return true;
            }
            Key::Function(3) => {
                if event.mods.shift {
                    self.find_prev_cmd(tx);
                } else {
                    self.find_next_cmd(tx);
                }
                return true;
            }
            _ => {}
        }
        if event.is_command('f') && !event.mods.alt && !event.mods.shift {
            self.open_find(false, tx);
            return true;
        }
        if event.is_command('h') && !event.mods.alt && !event.mods.shift {
            self.open_find(true, tx);
            return true;
        }
        if event.is_command('g') && !event.mods.alt && !event.mods.shift {
            self.open_goto_line(tx);
            return true;
        }
        // The editor's format chords are not text-field commands: do not let
        // them reformat the document from inside the find bar.
        if is_format_chord(event) {
            return true;
        }
        false
    }

    /// Handles the go-to-line field's keys.
    pub(crate) fn goto_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        match event.key {
            Key::Escape => {
                self.cancel_goto_line();
                self.focus_editor_field(tx);
                true
            }
            Key::Enter => {
                self.submit_goto_line(tx);
                true
            }
            _ => false,
        }
    }

    /// The editor keymap's transient UI and formatting keys. Called from the
    /// source field first, and from the global `on_key` when the focus is in
    /// the preview or a toolbar, so `Ctrl+F` always finds in edit mode (E-21).
    pub(crate) fn editor_ui_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.wiki_menu_key(event, tx) {
            return true;
        }
        if self.slash_menu().is_some() {
            match event.key {
                Key::Escape => {
                    self.close_slash_menu();
                    return true;
                }
                Key::Enter => {
                    self.submit_slash_menu(tx);
                    return true;
                }
                Key::Up => {
                    self.move_slash_selection(-1);
                    return true;
                }
                Key::Down => {
                    self.move_slash_selection(1);
                    return true;
                }
                _ => {}
            }
        }
        if event.key == Key::Escape {
            if self.editor.goto_line.is_some() {
                self.cancel_goto_line();
                return true;
            }
            if self.find_bar_visible() {
                self.close_find(tx);
                return true;
            }
            return false;
        }
        if event.is_command('f') && !event.mods.alt && !event.mods.shift {
            self.open_find(false, tx);
            return true;
        }
        if event.is_command('h') && !event.mods.alt && !event.mods.shift {
            self.open_find(true, tx);
            return true;
        }
        if event.is_command('g') && !event.mods.shift {
            self.open_goto_line(tx);
            return true;
        }
        if event.is_command('d') && !event.mods.alt && !event.mods.shift {
            return self.select_next_occurrence_cmd(tx);
        }
        // E-29: Ctrl+Alt (not plain Alt, which moves/duplicates lines) adds a
        // caret on the neighbouring line. Rune owns the caret set and paints it.
        if event.mods.ctrl && event.mods.alt && !event.mods.shift && matches!(event.key, Key::Up | Key::Down) {
            return self.add_caret_cmd(event.key == Key::Down, tx);
        }
        if event.key == Key::Function(3) {
            if event.mods.shift {
                self.find_prev_cmd(tx);
            } else {
                self.find_next_cmd(tx);
            }
            return true;
        }
        if let Some(id) = editor_chord(event) {
            return self.run_command(id, tx);
        }
        false
    }

    /// [`Self::editor_ui_key`] for the global router, which only reaches here
    /// when no focused field consumed the key.
    pub(crate) fn editor_context_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.active_tab().is_none_or(|tab| tab.view.mode != Mode::Editor) {
            return false;
        }
        // E-33: after Escape left the source, Tab within two seconds leaves the
        // editor for the toolbar instead of doing anything to the text.
        if crate::indent::plain_tab(event) && self.escape_then_tab(tx) {
            return true;
        }
        // With the preview or a toolbar focused, undo/redo still walks the
        // session's journal in block mode instead of doing nothing.
        if self.active_tab().and_then(|tab| tab.view.editor.as_ref()).is_some_and(|editor| {
            editor.block_mode_active()
                && !event.mods.alt
                && (event.is_command('z') || (event.is_command('y') && !event.mods.shift))
        }) {
            return self.block_history(event, tx);
        }
        if event.key == Key::Escape {
            if self.slash_menu().is_some() {
                self.close_slash_menu();
                return true;
            }
            if self.editor.goto_line.is_some() {
                self.cancel_goto_line();
                return true;
            }
            if self.find_bar_visible() {
                self.close_find(tx);
                return true;
            }
            return false;
        }
        if event.is_command('f') && !event.mods.alt && !event.mods.shift {
            self.open_find(false, tx);
            return true;
        }
        if event.is_command('h') && !event.mods.alt && !event.mods.shift {
            self.open_find(true, tx);
            return true;
        }
        if event.is_command('g') && !event.mods.shift {
            self.open_goto_line(tx);
            return true;
        }
        if event.is_command('d') && !event.mods.alt && !event.mods.shift {
            return self.select_next_occurrence_cmd(tx);
        }
        if event.mods.ctrl && event.mods.alt && !event.mods.shift && matches!(event.key, Key::Up | Key::Down) {
            return self.add_caret_cmd(event.key == Key::Down, tx);
        }
        if event.key == Key::Function(3) {
            if event.mods.shift {
                self.find_prev_cmd(tx);
            } else {
                self.find_next_cmd(tx);
            }
            return true;
        }
        if let Some(id) = editor_chord(event) {
            return self.run_command(id, tx);
        }
        false
    }
}

/// The editor's own shortcuts, shown in the Help dialog beside the global
/// command table (several are context-dependent and not table entries).
pub fn editor_keys() -> Vec<(String, String)> {
    vec![
        (lmdv_i18n::t!("keys.bik").to_owned(), "Ctrl+B · Ctrl+I · Ctrl+K".to_owned()),
        (lmdv_i18n::t!("keys.findReplace").to_owned(), "Ctrl+F · Ctrl+H".to_owned()),
        (lmdv_i18n::t!("keys.findMatch").to_owned(), "F3 · Shift+F3".to_owned()),
        (lmdv_i18n::t!("keys.moveLine").to_owned(), "Alt+↑ · Alt+↓".to_owned()),
        (lmdv_i18n::t!("keys.dupLine").to_owned(), "Shift+Alt+↓".to_owned()),
        (lmdv_i18n::t!("keys.nextOccurrence").to_owned(), "Ctrl+D".to_owned()),
        (lmdv_i18n::t!("cmd.deleteLine").to_owned(), "Ctrl+Shift+K".to_owned()),
        (lmdv_i18n::t!("cmd.comment").to_owned(), "Ctrl+/".to_owned()),
        (lmdv_i18n::t!("cm.gotoLine").to_owned(), "Ctrl+G · Ctrl+Alt+G".to_owned()),
        (lmdv_i18n::t!("keys.slash").to_owned(), "/".to_owned()),
    ]
}

/// The editor-only chords that change the document (E-23–E-31). They win over
/// the reader's `Ctrl+B`/`Ctrl+I` while editing, as in the original.
fn editor_chord(event: &KeyEvent) -> Option<&'static str> {
    let mods = event.mods;
    if event.is_command('b') && !mods.alt && !mods.shift {
        return Some("edit.bold");
    }
    if event.is_command('i') && !mods.alt && !mods.shift {
        return Some("edit.italic");
    }
    if event.is_command('x') && mods.shift && !mods.alt {
        return Some("edit.strike");
    }
    if event.is_command('m') && mods.shift && !mods.alt {
        return Some("edit.code");
    }
    if event.is_command('k') && !mods.alt && !mods.shift {
        return Some("edit.link");
    }
    if event.is_command('1') && !mods.alt && !mods.shift {
        return Some("edit.heading-1");
    }
    if event.is_command('2') && !mods.alt && !mods.shift {
        return Some("edit.heading-2");
    }
    if event.is_command('3') && !mods.alt && !mods.shift {
        return Some("edit.heading-3");
    }
    if (event.is_command('/') || event.is_command('7')) && mods.shift {
        return Some("edit.comment");
    }
    if event.is_command('/') && !mods.alt {
        return Some("edit.comment");
    }
    if event.is_command('k') && mods.shift && !mods.alt {
        return Some("edit.delete-line");
    }
    if mods.alt && !mods.ctrl && !mods.shift && event.key == Key::Up {
        return Some("edit.move-line-up");
    }
    if mods.alt && !mods.ctrl && !mods.shift && event.key == Key::Down {
        return Some("edit.move-line-down");
    }
    if mods.alt && mods.shift && !mods.ctrl && event.key == Key::Down {
        return Some("edit.duplicate-line");
    }
    if alt_letter(event, 'l') {
        return Some("edit.select-line");
    }
    None
}

fn alt_letter(event: &KeyEvent, letter: char) -> bool {
    let mods = event.mods;
    if !mods.alt || mods.ctrl || mods.cmd || mods.shift {
        return false;
    }
    match &event.key {
        Key::Command(found) => *found == letter.to_ascii_lowercase(),
        Key::Text(text) => text.eq_ignore_ascii_case(&letter.to_string()),
        _ => false,
    }
}

/// Whether a key is one of the editor's format chords, for the find fields to
/// swallow instead of reformatting the document.
fn is_format_chord(event: &KeyEvent) -> bool {
    editor_chord(event).is_some()
}

/// Matches `/query` at the start of the caret's line, outside fenced and
/// indented code and HTML blocks (E-28).
///
/// The gating reads a bounded [`MarkdownContext`] instead of walking every
/// line before the caret: a frame cannot afford a whole-document scan, and a
/// stale `MdDoc` would lag the caret (OI-061). `refresh_slash_menu` passes the
/// revision-cached tree; tests pass a freshly built one.
#[cfg(test)]
fn slash_query_at(text: &str, caret: usize) -> Option<(usize, String)> {
    let context = lmdv_edit::markdown_context(text, caret, lmdv_edit::CONTEXT_WINDOW_BYTES);
    slash_query_at_in(text, caret, &context)
}

fn slash_query_at_in(text: &str, caret: usize, context: &MarkdownContext) -> Option<(usize, String)> {
    let caret = caret.min(text.len());
    let line_start = text[..caret].rfind('\n').map_or(0, |offset| offset + 1);
    let before = &text[line_start..caret];
    let indent = before.len() - before.trim_start_matches([' ', '\t']).len();
    if indent >= 4 {
        return None;
    }
    let rest = &before[indent..];
    let query = rest.strip_prefix('/')?;
    if !query.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        return None;
    }
    let line = text[line_start..].split('\n').next().unwrap_or("");
    if line.trim_start().starts_with('<') {
        return None;
    }
    let probe = syntax_probe(caret, text.len());
    if context.in_code(probe) || context.in_html(probe) {
        return None;
    }
    Some((line_start + indent, query.to_owned()))
}

/// A title for an extracted document: the first non-empty line with common
/// Markdown block markers stripped, capped at 60 characters.
pub fn extracted_title(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("");
    let mut line = line.trim_start_matches(['#', '>', ' ']).trim();
    for prefix in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "+ [ ] ", "- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            line = rest.trim();
            break;
        }
    }
    let digits = line.bytes().take_while(|byte| byte.is_ascii_digit()).count();
    if digits > 0
        && matches!(line.as_bytes().get(digits), Some(b'.') | Some(b')'))
        && line.as_bytes().get(digits + 1) == Some(&b' ')
    {
        line = line[digits + 2..].trim();
    }
    let title: String = line
        .trim_matches(['*', '_', '`'])
        .chars()
        .filter(|ch| !ch.is_control())
        .take(60)
        .collect::<String>()
        .trim()
        .replace(['[', ']'], "");
    if title.is_empty() { lmdv_i18n::t!("extract.titleFallback").to_owned() } else { title }
}

/// The `[[…` query before `caret`, when the caret is inside an unclosed wiki
/// link on the current line and not inside code or raw HTML (OI-248).
fn wiki_query_at_in(text: &str, caret: usize, context: &MarkdownContext) -> Option<(usize, String)> {
    let caret = caret.min(text.len());
    let line_start = text[..caret].rfind('\n').map_or(0, |offset| offset + 1);
    let before = &text[line_start..caret];
    let open = before.rfind("[[")?;
    let query = &before[open + 2..];
    if query.contains("]]") || query.contains('[') || query.contains(']') {
        return None;
    }
    let probe = syntax_probe(caret, text.len());
    if context.in_code(probe) || context.in_html(probe) {
        return None;
    }
    Some((line_start + open, query.to_owned()))
}

fn plain_line_number(spec: &str) -> Option<usize> {
    if spec.is_empty() || !spec.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    spec.parse().ok()
}

/// Go-to-line for block mode (E-31): the same `40`, `+N`, `-N`, `N%` and
/// `line:col` grammar as the single field, mapped onto the whole source and
/// then onto the block holding the target.
fn goto_block_line(editor: &mut EditorSession, spec: &str) -> Option<usize> {
    let (line, byte) = {
        let text = editor.text();
        let start = editor.selection().start.min(text.len());
        let current = text[..start].bytes().filter(|&byte| byte == b'\n').count();
        lmdv_edit::goto_target_offset(text, spec, current)?
    };
    editor.set_selection(byte..byte);
    Some(line)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListKind {
    Bullet,
    Ordered,
    Task,
}

/// The heading level at the caret's first selected line (E-25).
///
/// ATX markers win on their own line; otherwise a Setext underline gives H1
/// (`===`) or H2 (`---`), whether the caret is on the text line or on the
/// underline. The commands still toggle ATX headings: Setext is only read for
/// the format bar's active state.
fn heading_level(text: &str, line_start: usize, line_end: usize) -> u8 {
    let line = &text[line_start..line_end];
    if let Some(level) = atx_heading(line) {
        return level;
    }
    if let Some(level) = setext_underline(line) {
        // The underline alone is not a heading unless it follows heading text;
        // after a blank line (or a block marker) it is a rule or a list item.
        let above_end = line_start.saturating_sub(1);
        let above_start = text[..above_end].rfind('\n').map_or(0, |offset| offset + 1);
        let has_text_above = above_end > above_start && setext_text_line(&text[above_start..above_end]);
        return if has_text_above { level } else { 0 };
    }
    if !setext_text_line(line) || line_end >= text.len() {
        return 0;
    }
    let next_start = line_end + 1;
    let next_end = text[next_start..].find('\n').map_or(text.len(), |offset| next_start + offset);
    setext_underline(&text[next_start..next_end]).unwrap_or(0)
}

/// Whether a line can be the text above a Setext underline: a paragraph line,
/// not a heading, list item, quote, table row or rule.
fn setext_text_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || setext_underline(line).is_some() {
        return false;
    }
    if matches!(trimmed.as_bytes()[0], b'#' | b'>' | b'<' | b'|') {
        return false;
    }
    let body = trimmed.trim();
    if body.len() == 1 && matches!(body.as_bytes()[0], b'+' | b'-' | b'*') {
        return false;
    }
    let marker = *body.as_bytes().first().unwrap_or(&b' ');
    if matches!(marker, b'*' | b'_') && body.bytes().all(|byte| byte == marker) {
        return false;
    }
    list_prefix(trimmed).is_none()
}

fn atx_heading(line: &str) -> Option<u8> {
    let trimmed = line.trim_start();
    let hashes = trimmed.bytes().take_while(|&byte| byte == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    if hashes == trimmed.len() || trimmed.as_bytes().get(hashes).is_some_and(|&byte| byte == b' ' || byte == b'\t') {
        Some(hashes as u8)
    } else {
        None
    }
}

/// A Setext underline: one or more `=` (H1) or `-` (H2) marks with at most
/// three leading spaces and only trailing whitespace after them.
fn setext_underline(line: &str) -> Option<u8> {
    if line.len() - line.trim_start_matches(' ').len() > 3 {
        return None;
    }
    let trimmed = line.trim();
    let marker = *trimmed.as_bytes().first()?;
    let level = match marker {
        b'=' => 1,
        b'-' => 2,
        _ => return None,
    };
    trimmed.bytes().all(|byte| byte == marker).then_some(level)
}

fn list_prefix(line: &str) -> Option<(usize, ListKind)> {
    let trimmed = line.trim_start();
    let offset = line.len() - trimmed.len();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 6
        && matches!(bytes[0], b'-' | b'*' | b'+')
        && bytes[1] == b' '
        && bytes[2] == b'['
        && matches!(bytes[3], b' ' | b'x' | b'X')
        && bytes[4] == b']'
        && bytes[5] == b' '
    {
        return Some((offset + 6, ListKind::Task));
    }
    let mut digits = 0;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits > 0 && matches!(bytes.get(digits), Some(b'.') | Some(b')')) && bytes.get(digits + 1) == Some(&b' ') {
        return Some((offset + digits + 2, ListKind::Ordered));
    }
    if bytes.len() >= 2 && matches!(bytes[0], b'-' | b'*' | b'+') && bytes[1] == b' ' {
        return Some((offset + 2, ListKind::Bullet));
    }
    None
}

fn marker_active(text: &str, from: usize, to: usize, marker: &str) -> bool {
    let (mut from, mut to) = (from.min(text.len()), to.min(text.len()));
    if from > to {
        std::mem::swap(&mut from, &mut to);
    }
    if from == to {
        match word_at(text, from) {
            Some((start, end)) => {
                from = start;
                to = end;
            }
            None => return false,
        }
    } else {
        let selected = &text[from..to];
        let leading = selected.len() - selected.trim_start().len();
        let trailing = selected.len() - selected.trim_end().len();
        from += leading;
        to = to.saturating_sub(trailing);
        if from > to {
            to = from;
        }
    }
    let inner = &text[from..to];
    let width = marker.len();
    if inner.len() >= 2 * width
        && inner.starts_with(marker)
        && inner.ends_with(marker)
        && (marker != "*" || !inner.starts_with("**") || inner.starts_with("***"))
    {
        return true;
    }
    wrapped_by(text, from, to, marker)
}

fn wrapped_by(text: &str, from: usize, to: usize, marker: &str) -> bool {
    let width = marker.len();
    if from < width || to + width > text.len() {
        return false;
    }
    if marker == "*" || marker == "**" {
        let before = run_len_before(text, from, '*');
        let after = run_len_after(text, to, '*');
        if marker == "*" { before % 2 == 1 && after % 2 == 1 } else { before >= 2 && after >= 2 }
    } else {
        text[..from].ends_with(marker) && text[to..].starts_with(marker)
    }
}

fn run_len_before(text: &str, at: usize, ch: char) -> usize {
    let mut len = 0;
    for found in text[..at].chars().rev() {
        if found != ch {
            break;
        }
        len += 1;
    }
    len
}

fn run_len_after(text: &str, at: usize, ch: char) -> usize {
    let mut len = 0;
    for found in text[at..].chars() {
        if found != ch {
            break;
        }
        len += 1;
    }
    len
}

fn word_at(text: &str, at: usize) -> Option<(usize, usize)> {
    let at = at.min(text.len());
    let mut start = at;
    while let Some((offset, ch)) = text[..start].char_indices().next_back() {
        if is_word(ch) {
            start = offset;
        } else {
            break;
        }
    }
    let mut end = at;
    for (offset, ch) in text[at..].char_indices() {
        if is_word(ch) {
            end = at + offset + ch.len_utf8();
        } else {
            break;
        }
    }
    (start < end).then_some((start, end))
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_query_only_opens_at_a_line_start_outside_fences() {
        assert_eq!(slash_query_at("text\n/ta", 8), Some((5, "ta".to_owned())));
        assert_eq!(slash_query_at("  /ta", 5), Some((2, "ta".to_owned())));
        assert_eq!(slash_query_at("text /ta", 8), None);
        assert_eq!(slash_query_at("```\n/ta", 7), None);
        assert_eq!(slash_query_at("text\n```js\n/ta", 12), None);
        assert_eq!(slash_query_at("text\n```js\ncode\n```\n/ta", 23), Some((20, "ta".to_owned())));
        assert_eq!(slash_query_at("    /ta", 7), None, "indented code is suppressed");
    }

    #[test]
    fn slash_items_match_the_start_of_any_word() {
        let all = slash_items("");
        assert_eq!(all.len(), SLASH_ACTIONS.len());
        let table: Vec<&str> = slash_items("ta").iter().map(|item| item.command).collect();
        assert!(table.contains(&"edit.insert-table"), "{table:?}");
        assert!(table.contains(&"edit.list-task"), "{table:?}");
        assert!(!table.contains(&"edit.insert-tip"), "`ta` does not match Tip: {table:?}");
        assert!(slash_items("ti").iter().any(|item| item.command == "edit.insert-tip"));
        assert!(!table.contains(&"edit.quote"), "{table:?}");
        assert_eq!(slash_items("table").len(), 1);
        assert!(slash_items("zzz").is_empty());
    }

    #[test]
    fn headings_and_lists_are_detected_for_the_format_bar() {
        assert_eq!(heading_level("## Two", 0, 6), 2);
        assert_eq!(heading_level("  ### Three", 0, 11), 3);
        assert_eq!(heading_level("#tag", 0, 4), 0);
        assert_eq!(heading_level("text", 0, 4), 0);
        assert_eq!(heading_level("Title\n=====", 0, 5), 1, "a Setext text line is H1");
        assert_eq!(heading_level("Title\n=====", 6, 11), 1, "and so is its underline");
        assert_eq!(heading_level("Subtitle\n-----", 0, 8), 2, "a `-` underline is H2");
        assert_eq!(heading_level("text\n\n---", 6, 9), 0, "a rule after a blank line is not a heading");
        assert_eq!(heading_level("- item\n-", 7, 8), 0, "a list item above a lone `-` is not a heading");
        assert_eq!(heading_level("# Heading\n---", 10, 13), 0, "a heading is not Setext text");
        assert_eq!(heading_level("***\n---", 4, 7), 0, "a rule is not Setext text");
        assert_eq!(list_prefix("- [x] task").map(|(_, kind)| kind), Some(ListKind::Task));
        assert_eq!(list_prefix("12. ordered").map(|(_, kind)| kind), Some(ListKind::Ordered));
        assert_eq!(list_prefix("  - bullet").map(|(_, kind)| kind), Some(ListKind::Bullet));
    }

    #[test]
    fn inline_active_state_follows_the_markers() {
        let text = "**bold** and *italic* and `code`";
        assert!(marker_active(text, 2, 2, "**"));
        assert!(!marker_active(text, 2, 2, "*") || text.starts_with("**"));
        assert!(marker_active(text, 14, 14, "*"));
        assert!(marker_active("`code`", 2, 2, "`"));
        assert!(!marker_active("`code`", 0, 0, "~~"));
        assert!(!marker_active("plain", 2, 2, "~~"));

        let selected = "**bold**";
        assert!(marker_active(selected, 0, selected.len(), "**"));
        assert!(!marker_active(selected, 0, selected.len(), "~~"));
    }

    #[test]
    fn the_editor_font_is_the_reading_size_at_875() {
        let default = EditorMetrics::for_reader(16);
        assert_eq!(default.size, 14.0, "16 pt reads, 14 pt edits (E-37)");
        assert!((default.line_height - 22.4).abs() < 1e-4, "1.6 lines at 14 pt");
        let largest = EditorMetrics::for_reader(22);
        assert_eq!(largest.size, 19.25, "22 pt reads, 19.25 pt edits");
        assert!((largest.line_height - 30.8).abs() < 1e-4, "the line height stays proportional");
        assert_eq!(EditorMetrics::for_reader(13).size, 11.375, "the smallest step scales too");
    }

    #[test]
    fn the_editor_field_keeps_the_kit_mono_family() {
        let kit = rune_kit::Kit::neutral(false);
        let style = EditorMetrics::for_reader(16).field(kit.ty.mono);
        assert_eq!(style.size, 14.0);
        assert_eq!(style.family, kit.ty.mono.family, "the source stays monospaced");
        assert_eq!(style.weight, kit.ty.mono.weight);
        assert_eq!(style.line_height, 22.4);
        assert_ne!(style.size, kit.ty.mono.size, "the kit's 12 pt control size is not the editor's");
    }
}

#[cfg(test)]
mod transform_and_wiki_tests {
    use super::*;

    fn edit_with(text: &str, from: usize, to: usize) -> TextEdit {
        let mut edit = TextEdit::new(text);
        edit.set_selection(from, to);
        edit
    }

    #[test]
    fn case_transforms_use_the_selection_or_the_whole_line_when_collapsed() {
        let mut edit = edit_with("hello wORLD again", 0, 5);
        assert!(run_text_transform(TextTransform::Uppercase, &mut edit));
        assert_eq!(edit.text, "HELLO wORLD again");
        edit.undo();
        assert_eq!(edit.text, "hello wORLD again", "one undo step");

        let mut lower = edit_with("Hello WORLD", 0, 5);
        assert!(run_text_transform(TextTransform::Lowercase, &mut lower));
        assert_eq!(lower.text, "hello WORLD");

        let mut caret = TextEdit::new("hello wORLD\ndon't STOP\n");
        caret.set_caret(2);
        assert!(run_text_transform(TextTransform::TitleCase, &mut caret));
        assert_eq!(caret.text, "Hello World\ndon't STOP\n", "only the caret's line changes");

        let mut title = edit_with("don't stop HERE", 0, 17);
        assert!(run_text_transform(TextTransform::TitleCase, &mut title));
        assert_eq!(title.text, "Don't Stop Here");
        assert!(!run_text_transform(TextTransform::TitleCase, &mut title), "a second press is a no-op");
    }

    #[test]
    fn line_transforms_sort_dedupe_toggle_and_renumber_selected_lines() {
        let mut sort = edit_with("c\na\nb\nd\n", 0, 5);
        assert!(run_text_transform(TextTransform::SortLines, &mut sort));
        assert_eq!(sort.text, "a\nb\nc\nd\n");
        assert_eq!(&sort.text[sort.range().0..sort.range().1], "a\nb\nc");

        let mut dedupe = TextEdit::new("b\na\nb\nc\na\n");
        dedupe.set_selection(0, dedupe.text.len());
        assert!(run_text_transform(TextTransform::DedupeLines, &mut dedupe));
        assert_eq!(dedupe.text, "b\na\nc\n");

        let mut tasks = TextEdit::new("- [ ] one\n  - [x] two\nplain\n1. [ ] ordered\n");
        tasks.set_selection(0, tasks.text.len());
        assert!(run_text_transform(TextTransform::ToggleTask, &mut tasks));
        assert_eq!(tasks.text, "- [x] one\n  - [ ] two\nplain\n1. [x] ordered\n");
        tasks.undo();
        assert_eq!(tasks.text, "- [ ] one\n  - [x] two\nplain\n1. [ ] ordered\n");

        let mut renumber = TextEdit::new("3. alpha\n7. beta\n   5. x\n   9. y\n9. gamma\n");
        renumber.set_selection(0, renumber.text.len());
        assert!(run_text_transform(TextTransform::RenumberList, &mut renumber));
        assert_eq!(renumber.text, "3. alpha\n4. beta\n   5. x\n   6. y\n5. gamma\n");

        let mut no_task = edit_with("plain line", 0, 0);
        assert!(!run_text_transform(TextTransform::ToggleTask, &mut no_task), "no checkbox means no change");
    }

    #[test]
    fn wiki_queries_need_an_unclosed_bracket_outside_code() {
        let context =
            |text: &str, caret: usize| lmdv_edit::markdown_context(text, caret, lmdv_edit::CONTEXT_WINDOW_BYTES);
        let text = "See [[re";
        assert_eq!(wiki_query_at_in(text, text.len(), &context(text, text.len())), Some((4, "re".to_owned())));
        let closed = "See [[readme]] after";
        assert_eq!(wiki_query_at_in(closed, 12, &context(closed, 12)), Some((4, "readme".to_owned())));
        assert_eq!(wiki_query_at_in(closed, closed.len(), &context(closed, closed.len())), None);
        let code = "```\n[[re";
        assert_eq!(wiki_query_at_in(code, code.len(), &context(code, code.len())), None);
        let empty = "See [[";
        assert_eq!(wiki_query_at_in(empty, empty.len(), &context(empty, empty.len())), Some((4, String::new())));
    }

    #[test]
    fn extracted_titles_strip_common_markdown_markers() {
        assert_eq!(extracted_title("## My note\n\nBody"), "My note");
        assert_eq!(extracted_title("\n\n- [ ] Task item\nmore"), "Task item");
        assert_eq!(extracted_title("3. Third item"), "Third item");
        assert_eq!(extracted_title("`code` title"), "code` title");
        lmdv_i18n::with_locale("en", || assert_eq!(extracted_title("   \n  "), "Extracted note"));
    }
}
