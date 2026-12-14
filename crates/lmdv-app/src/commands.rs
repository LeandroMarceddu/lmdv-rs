//! The one command table behind menus, toolbar buttons, shortcuts and the
//! palette.
//!
//! Every entry has a stable English id, a display title, a category, keywords,
//! default shortcut strings, an enabled predicate and an optional checked
//! predicate. P1 ships File, View and Help commands; later slices append to the
//! same table.

use lmdv_core::ShortcutOverrides;

use crate::window::{NoticeKind, WindowState};
use rune::{FileDialogOptions, FileHandle, Key, KeyEvent, Tx};

/// The menu/palette group a command belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandCategory {
    File,
    Edit,
    View,
    Tab,
    Window,
    Export,
    Settings,
    Help,
}

impl CommandCategory {
    /// The category's display name.
    pub const fn title(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::View => "View",
            Self::Tab => "Tab",
            Self::Window => "Window",
            Self::Export => "Export",
            Self::Settings => "Settings",
            Self::Help => "Help",
        }
    }
}

/// One command. `run` never does disk I/O; it mutates window state or asks the
/// host for a dialog or quit through `Tx`.
pub struct CommandSpec {
    /// Stable English id, never localized.
    pub id: &'static str,
    /// Display title (an i18n key in later slices).
    pub title: &'static str,
    /// Menu group.
    pub category: CommandCategory,
    /// Extra search words.
    pub keywords: &'static [&'static str],
    /// Default shortcut spellings, e.g. `Ctrl+O`, shown in Help and matched by
    /// [`key_matches`].
    pub default_keys: &'static [&'static str],
    /// What the command does.
    pub run: fn(&mut WindowState, &mut Tx),
    /// Whether it can run now. Cheap: never probes disk.
    pub enabled: fn(&WindowState) -> bool,
    /// Whether it is currently on (a toggle), for menu check marks.
    pub checked: Option<fn(&WindowState) -> bool>,
}

impl std::fmt::Debug for CommandSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandSpec")
            .field("id", &self.id)
            .field("category", &self.category)
            .field("default_keys", &self.default_keys)
            .finish_non_exhaustive()
    }
}

/// The Markdown extensions the original file dialog offers.
pub const MARKDOWN_EXTENSIONS: [&str; 8] = ["md", "markdown", "mdown", "mkd", "mkdn", "mdwn", "markdn", "mdtxt"];

fn open_file(_: &mut WindowState, tx: &mut Tx) {
    let options =
        FileDialogOptions { title: lmdv_i18n::t!("dialog.openFile").to_owned(), ..FileDialogOptions::default() }
            .filter(lmdv_i18n::t!("filter.markdown"), &MARKDOWN_EXTENSIONS);
    tx.pick_files(options, |state: &mut WindowState, result, tx| match result {
        Ok(Some(handles)) => open_selected_files(state, handles, tx),
        Ok(None) => {}
        Err(error) => state.notice_kind(lmdv_i18n::t!("msg.fileDialogFailed", "err" => error), NoticeKind::Error),
    });
}

/// Opens the files picked by `Ctrl-O` (T-32): the first in front, the rest in
/// selection order behind it, each its own tab. A handle without a local path
/// (a web or document provider) cannot back a file document and is skipped;
/// native desktop hosts always deliver path-backed handles.
fn open_selected_files(state: &mut WindowState, handles: Vec<FileHandle>, tx: &mut Tx) {
    let mut paths = handles.into_iter().filter_map(|handle| handle.path().map(|path| path.to_path_buf()));
    let Some(first) = paths.next() else { return };
    state.open_path(first);
    for path in paths {
        state.open_path_background(path);
    }
    state.apply_pending_scroll(tx);
}

fn paste_document(state: &mut WindowState, tx: &mut Tx) {
    state.paste_as_document(tx);
}

fn copy_path(state: &mut WindowState, tx: &mut Tx) {
    state.copy_path_to_clipboard(tx);
}

fn reveal(state: &mut WindowState, _: &mut Tx) {
    state.reveal_path();
}

fn new_tab(state: &mut WindowState, _: &mut Tx) {
    state.new_start_tab();
}

fn open_folder(state: &mut WindowState, tx: &mut Tx) {
    state.open_folder_dialog(tx);
}

fn folder_search(state: &mut WindowState, tx: &mut Tx) {
    state.open_folder_search(tx);
}

fn browser_git_status(state: &mut WindowState, _: &mut Tx) {
    state.request_git_status();
}

fn git_diff_head(state: &mut WindowState, _: &mut Tx) {
    state.diff_against_head();
}

fn new_window(state: &mut WindowState, _: &mut Tx) {
    state.request_new_window();
}

fn move_tab_new_window(state: &mut WindowState, _: &mut Tx) {
    if let Some(tab) = state.active_tab().map(|tab| tab.id) {
        state.move_tab_to_new_window(tab);
    }
}

fn move_tab_to_window_menu(state: &mut WindowState, _: &mut Tx) {
    if let Some(tab) = state.active_tab().map(|tab| tab.id) {
        state.show_tab_window_menu(tab, None);
    }
}

fn close_tab(state: &mut WindowState, tx: &mut Tx) {
    state.close_active_tab();
    state.apply_pending_scroll(tx);
}

fn close_window(state: &mut WindowState, _: &mut Tx) {
    state.request_close_window();
}

fn toggle_edit(state: &mut WindowState, tx: &mut Tx) {
    state.toggle_editor_mode(tx);
}

fn save(state: &mut WindowState, tx: &mut Tx) {
    state.request_save_active(tx);
}

fn save_as(state: &mut WindowState, tx: &mut Tx) {
    state.request_save_as_active(tx);
}

/// OI-244: rename or move the active file-backed document; links are only
/// rewritten after the confirmation dialog.
fn rename_document(state: &mut WindowState, tx: &mut Tx) {
    state.open_rename_dialog();
    if state.rename_dialog_open() {
        tx.focus(crate::view::RENAME_NAME_KEY, false);
    }
}

fn reload(state: &mut WindowState, tx: &mut Tx) {
    state.request_reload(tx);
}

fn toggle_preview(state: &mut WindowState, _: &mut Tx) {
    state.toggle_preview();
}

/// OI-214: open the full-window slide presentation of the active document.
fn present(state: &mut WindowState, tx: &mut Tx) {
    state.open_presentation(tx);
}

/// OI-215: flip the persisted typewriter/focus-mode preference.
fn toggle_focus_mode(state: &mut WindowState, _: &mut Tx) {
    state.toggle_focus_mode();
}

fn find(state: &mut WindowState, tx: &mut Tx) {
    state.open_find(false, tx);
}

fn replace(state: &mut WindowState, tx: &mut Tx) {
    state.open_find(true, tx);
}

/// OI-249: opens the folder-wide replace dialog with its mandatory preview.
fn bulk_replace(state: &mut WindowState, tx: &mut Tx) {
    state.open_bulk_replace_dialog();
    if state.bulk_dialog_open() {
        tx.focus(crate::view::BULK_FIND_KEY, false);
    }
}

fn find_next(state: &mut WindowState, tx: &mut Tx) {
    state.find_next_cmd(tx);
}

fn find_previous(state: &mut WindowState, tx: &mut Tx) {
    state.find_prev_cmd(tx);
}

fn reader_find_open(state: &mut WindowState, tx: &mut Tx) {
    state.open_reader_find(tx);
}

fn reader_find_next(state: &mut WindowState, tx: &mut Tx) {
    state.reader_find_next(tx);
}

fn reader_find_previous(state: &mut WindowState, tx: &mut Tx) {
    state.reader_find_prev(tx);
}

fn reader_find_close(state: &mut WindowState, tx: &mut Tx) {
    state.close_reader_find(tx);
}

fn reader_find_whole_word(state: &mut WindowState, tx: &mut Tx) {
    state.toggle_reader_find_whole_word(tx);
}

fn reader_find_regex(state: &mut WindowState, tx: &mut Tx) {
    state.toggle_reader_find_regex(tx);
}

fn replace_current(state: &mut WindowState, tx: &mut Tx) {
    state.replace_current_cmd(tx);
}

fn replace_all(state: &mut WindowState, _: &mut Tx) {
    state.replace_all_cmd();
}

fn goto_line_command(state: &mut WindowState, tx: &mut Tx) {
    state.open_goto_line(tx);
}

fn toggle_find_case(state: &mut WindowState, _: &mut Tx) {
    state.toggle_find_case();
}

fn toggle_find_whole_word(state: &mut WindowState, _: &mut Tx) {
    state.toggle_find_whole_word();
}

fn toggle_find_regex(state: &mut WindowState, _: &mut Tx) {
    state.toggle_find_regex();
}

macro_rules! format_command {
    ($name:ident, $action:expr) => {
        fn $name(state: &mut WindowState, _: &mut Tx) {
            state.apply_format($action);
        }
    };
}

macro_rules! transform_command {
    ($name:ident, $transform:expr) => {
        fn $name(state: &mut WindowState, _: &mut Tx) {
            state.apply_text_transform($transform);
        }
    };
}

transform_command!(text_title_case, crate::edit_ui::TextTransform::TitleCase);
transform_command!(text_uppercase, crate::edit_ui::TextTransform::Uppercase);
transform_command!(text_lowercase, crate::edit_ui::TextTransform::Lowercase);
transform_command!(text_sort_lines, crate::edit_ui::TextTransform::SortLines);
transform_command!(text_dedupe_lines, crate::edit_ui::TextTransform::DedupeLines);
transform_command!(text_toggle_task, crate::edit_ui::TextTransform::ToggleTask);
transform_command!(text_renumber_list, crate::edit_ui::TextTransform::RenumberList);

fn extract_selection(state: &mut WindowState, tx: &mut Tx) {
    state.extract_selection_to_new_document(tx);
}

format_command!(bold, crate::edit_ui::FormatAction::Wrap("**"));
format_command!(italic, crate::edit_ui::FormatAction::Wrap("*"));
format_command!(strike, crate::edit_ui::FormatAction::Wrap("~~"));
format_command!(inline_code, crate::edit_ui::FormatAction::Wrap("`"));
format_command!(link, crate::edit_ui::FormatAction::Link);
format_command!(heading_1, crate::edit_ui::FormatAction::Heading(1));
format_command!(heading_2, crate::edit_ui::FormatAction::Heading(2));
format_command!(heading_3, crate::edit_ui::FormatAction::Heading(3));
format_command!(paragraph, crate::edit_ui::FormatAction::Heading(0));
format_command!(list_bullet, crate::edit_ui::FormatAction::Prefix(lmdv_edit::LinePrefix::Bullet));
format_command!(list_ordered, crate::edit_ui::FormatAction::Prefix(lmdv_edit::LinePrefix::Ordered));
format_command!(list_task, crate::edit_ui::FormatAction::Prefix(lmdv_edit::LinePrefix::Task));
format_command!(quote, crate::edit_ui::FormatAction::Prefix(lmdv_edit::LinePrefix::Quote));
format_command!(insert_table, crate::edit_ui::FormatAction::Block(lmdv_edit::BlockKind::Table));
format_command!(insert_mermaid, crate::edit_ui::FormatAction::Block(lmdv_edit::BlockKind::Mermaid));
format_command!(insert_math, crate::edit_ui::FormatAction::Block(lmdv_edit::BlockKind::Math));
format_command!(insert_code_block, crate::edit_ui::FormatAction::Block(lmdv_edit::BlockKind::Code));
format_command!(insert_note, crate::edit_ui::FormatAction::Block(lmdv_edit::BlockKind::Note));
format_command!(insert_tip, crate::edit_ui::FormatAction::Block(lmdv_edit::BlockKind::Tip));
format_command!(insert_warning, crate::edit_ui::FormatAction::Block(lmdv_edit::BlockKind::Warning));
format_command!(insert_divider, crate::edit_ui::FormatAction::Block(lmdv_edit::BlockKind::Divider));
format_command!(comment, crate::edit_ui::FormatAction::Comment);
format_command!(move_line_up, crate::edit_ui::FormatAction::MoveLineUp);
format_command!(move_line_down, crate::edit_ui::FormatAction::MoveLineDown);
format_command!(duplicate_line, crate::edit_ui::FormatAction::DuplicateLine);
format_command!(delete_line, crate::edit_ui::FormatAction::DeleteLine);
format_command!(select_line, crate::edit_ui::FormatAction::SelectLine);

fn quit(state: &mut WindowState, _: &mut Tx) {
    state.request_quit();
}

fn toggle_browser(state: &mut WindowState, tx: &mut Tx) {
    // F-18: a keyboard toggle focuses the pane; a toolbar press does not.
    state.toggle_browser_pane(tx, tx.by_keys());
}

fn toggle_outline(state: &mut WindowState, tx: &mut Tx) {
    state.toggle_outline();
    // F-18/P-09: the outline's choice is global (`toc-hidden`).
    state.persist_outline_visibility();
    // Closing the outline lets the section line appear once the page settles
    // (O-07); opening it takes the line away at once.
    tx.wake_at(state.ui.last_now + crate::section::SECTION_SETTLE_SECONDS + 0.02);
}

fn browser_wider(state: &mut WindowState, _: &mut Tx) {
    state.nudge_browser_pane(1, false);
}

fn browser_narrower(state: &mut WindowState, _: &mut Tx) {
    state.nudge_browser_pane(-1, false);
}

fn browser_default_width(state: &mut WindowState, _: &mut Tx) {
    state.reset_browser_pane_width();
}

fn browser_max_width(state: &mut WindowState, _: &mut Tx) {
    state.maximize_browser_pane();
}

fn outline_wider(state: &mut WindowState, _: &mut Tx) {
    state.nudge_outline_pane(1, false);
}

fn outline_narrower(state: &mut WindowState, _: &mut Tx) {
    state.nudge_outline_pane(-1, false);
}

fn outline_default_width(state: &mut WindowState, _: &mut Tx) {
    state.reset_outline_pane_width();
}

fn outline_max_width(state: &mut WindowState, _: &mut Tx) {
    state.maximize_outline_pane();
}

fn help_keys(state: &mut WindowState, _: &mut Tx) {
    state.open_help(crate::window::HelpView::Shortcuts);
}

fn open_settings(state: &mut WindowState, tx: &mut Tx) {
    state.open_settings(tx);
}

fn larger_text(state: &mut WindowState, _: &mut Tx) {
    state.bump_reader_size(1);
}

fn smaller_text(state: &mut WindowState, _: &mut Tx) {
    state.bump_reader_size(-1);
}

fn reset_text_size(state: &mut WindowState, _: &mut Tx) {
    state.reset_reader_size();
}

fn cycle_theme(state: &mut WindowState, _: &mut Tx) {
    state.cycle_theme();
}

fn share_menu(state: &mut WindowState, _: &mut Tx) {
    if state.share.menu_open {
        state.close_share_menu();
        return;
    }
    state.open_share_menu();
}

fn share_copy_rich(state: &mut WindowState, _: &mut Tx) {
    state.start_rich_copy();
}

fn share_print(state: &mut WindowState, _: &mut Tx) {
    state.print_document();
}

fn share_pdf(state: &mut WindowState, tx: &mut Tx) {
    state.request_export(crate::share::ExportFormat::Pdf, tx);
}

fn share_html(state: &mut WindowState, tx: &mut Tx) {
    state.request_export(crate::share::ExportFormat::Html, tx);
}

fn share_docx(state: &mut WindowState, tx: &mut Tx) {
    state.request_export(crate::share::ExportFormat::Docx, tx);
}

fn share_epub(state: &mut WindowState, tx: &mut Tx) {
    state.request_epub_export(tx);
}

fn share_break_h1(state: &mut WindowState, _: &mut Tx) {
    state.toggle_print_break_h1();
}

fn table_copy(state: &mut WindowState, tx: &mut Tx) {
    state.copy_table(tx);
}

fn table_preview(state: &mut WindowState, tx: &mut Tx) {
    state.open_table_preview(tx);
}

/// OI-250: opens the table grid editor on the selected table.
fn table_edit(state: &mut WindowState, tx: &mut Tx) {
    state.open_table_grid(tx);
}

fn table_filter_reset(state: &mut WindowState, _: &mut Tx) {
    state.clear_table_filter();
}

fn table_sort_reset(state: &mut WindowState, _: &mut Tx) {
    state.reset_table_sort();
}

fn nav_back(state: &mut WindowState, tx: &mut Tx) {
    state.nav_back(tx);
}

fn nav_forward(state: &mut WindowState, tx: &mut Tx) {
    state.nav_forward(tx);
}

fn next_tab(state: &mut WindowState, tx: &mut Tx) {
    if state.step_tab(1) {
        state.reveal_active_tab(tx);
        state.apply_pending_scroll(tx);
    }
}

fn previous_tab(state: &mut WindowState, tx: &mut Tx) {
    if state.step_tab(-1) {
        state.reveal_active_tab(tx);
        state.apply_pending_scroll(tx);
    }
}

fn reopen_tab(state: &mut WindowState, tx: &mut Tx) {
    if state.reopen_tab() {
        state.apply_pending_scroll(tx);
    }
}

fn toggle_pin(state: &mut WindowState, _: &mut Tx) {
    state.toggle_pin();
}

fn browser_up(state: &mut WindowState, _: &mut Tx) {
    state.browser_up();
}

fn reading_settings(state: &mut WindowState, tx: &mut Tx) {
    state.open_reading_settings(tx);
}

fn open_help(state: &mut WindowState, _: &mut Tx) {
    state.open_help(crate::window::HelpView::Full);
}

fn theme_system(state: &mut WindowState, _: &mut Tx) {
    state.set_theme(lmdv_core::ThemePref::System);
}

fn theme_light(state: &mut WindowState, _: &mut Tx) {
    state.set_theme(lmdv_core::ThemePref::Light);
}

fn theme_sepia(state: &mut WindowState, _: &mut Tx) {
    state.set_theme(lmdv_core::ThemePref::Sepia);
}

fn theme_dark(state: &mut WindowState, _: &mut Tx) {
    state.set_theme(lmdv_core::ThemePref::Dark);
}

fn theme_black(state: &mut WindowState, _: &mut Tx) {
    state.set_theme(lmdv_core::ThemePref::Black);
}

/// OI-205: opens the four built-in templates as a modal picker.
fn new_from_template(state: &mut WindowState, _: &mut Tx) {
    state.open_template_picker();
}

/// OI-202: collects every task in the open documents into the inbox panel.
fn task_inbox(state: &mut WindowState, _: &mut Tx) {
    state.open_task_inbox();
}

/// OI-204: copies a `file.md#section` link for the heading in view.
fn copy_anchor_link(state: &mut WindowState, tx: &mut Tx) {
    state.copy_current_heading_link(tx);
}

/// OI-206: the active file's reading-queue commands.
fn queue_add(state: &mut WindowState, _: &mut Tx) {
    state.reading_queue_add();
}

fn queue_remove(state: &mut WindowState, _: &mut Tx) {
    state.reading_queue_remove();
}

fn queue_next(state: &mut WindowState, tx: &mut Tx) {
    state.reading_queue_next(tx);
}

// ---- OI-245: named document bookmarks -------------------------------------

fn bookmark_add(state: &mut WindowState, tx: &mut Tx) {
    state.open_bookmark_dialog(crate::window::BookmarkAction::Add, tx);
}

fn bookmark_jump(state: &mut WindowState, tx: &mut Tx) {
    state.open_bookmark_dialog(crate::window::BookmarkAction::Jump, tx);
}

fn bookmark_delete(state: &mut WindowState, tx: &mut Tx) {
    state.open_bookmark_dialog(crate::window::BookmarkAction::Delete, tx);
}

fn bookmark_list(state: &mut WindowState, tx: &mut Tx) {
    state.open_bookmark_dialog(crate::window::BookmarkAction::List, tx);
}

// ---- OI-207/OI-208/OI-210: document navigation commands -------------------

fn backlinks(state: &mut WindowState, _: &mut Tx) {
    state.open_backlinks();
}

fn content_search(state: &mut WindowState, _: &mut Tx) {
    state.open_content_search(None);
}

fn workspace_save(state: &mut WindowState, _: &mut Tx) {
    state.open_workspaces(crate::window::WorkspaceAction::Save);
}

fn workspace_restore(state: &mut WindowState, _: &mut Tx) {
    state.open_workspaces(crate::window::WorkspaceAction::Restore);
}

fn workspace_delete(state: &mut WindowState, _: &mut Tx) {
    state.open_workspaces(crate::window::WorkspaceAction::Delete);
}

/// OI-211: opens the selected table's tools dialog.
fn table_tools(state: &mut WindowState, _: &mut Tx) {
    state.open_table_tools();
}

/// OI-212: opens the compare-two-tabs picker.
fn compare_tabs(state: &mut WindowState, _: &mut Tx) {
    state.open_compare();
}

/// OI-213: annotates the current reading block or source selection.
fn annotate(state: &mut WindowState, _: &mut Tx) {
    state.open_annotation();
}

/// OI-213: writes the active document's notes as a Markdown report.
fn export_annotations(state: &mut WindowState, _: &mut Tx) {
    state.export_annotations();
}

/// OI-223: opens the pure findings panel for the current document.
fn diagnostics(state: &mut WindowState, _: &mut Tx) {
    state.open_diagnostics();
}

/// OI-224: opens the bounded version-history panel for the current file.
fn snapshot_history(state: &mut WindowState, _: &mut Tx) {
    state.open_snapshots();
}

fn always(_: &WindowState) -> bool {
    true
}

/// OI-212: at least two file-backed tabs can be compared.
fn can_compare(state: &WindowState) -> bool {
    state.compare_documents().len() >= 2
}

/// OI-213: only a file-backed document has a sidecar to annotate.
fn can_annotate(state: &WindowState) -> bool {
    state.active_path().is_some() && reading_document(state)
}

/// OI-213: the export needs at least one stored note.
fn has_annotations(state: &WindowState) -> bool {
    state.active_path().is_some_and(|path| !state.annotations.for_document(&path).is_empty())
}

/// Back has a place in this tab's history (O-13).
fn nav_can_back(state: &WindowState) -> bool {
    state.nav_can_back()
}

/// Forward has a place in this tab's history (O-13).
fn nav_can_forward(state: &WindowState) -> bool {
    state.nav_can_forward()
}

fn browser_open(state: &WindowState) -> bool {
    state.left.is_open()
}

/// OI-227: git status needs a folder root and no request already running.
fn browser_root_open(state: &WindowState) -> bool {
    state.browser.root().is_some() && !state.browser.git_pending
}

/// OI-227: "Diff against HEAD" needs a real file, not a pasted document.
fn document_file_open(state: &WindowState) -> bool {
    state.active_tab().and_then(|tab| tab.document()).is_some_and(|document| document.key.borrow().path().is_some())
        && state.browser.git_head_pending.is_none()
}

fn outline_open(state: &WindowState) -> bool {
    state.right.is_open()
}

fn document_open(state: &WindowState) -> bool {
    state.active_document_id().is_some()
}

/// OI-244: a file-backed document is in front, so it can be renamed or moved.
fn file_backed_document(state: &WindowState) -> bool {
    state.active_tab().and_then(|tab| tab.document()).is_some_and(|document| document.key.borrow().path().is_some())
}

/// OI-249: folder-wide replace only exists while a browser folder root exists.
fn has_browser_root(state: &WindowState) -> bool {
    state.browser.root().is_some()
}

fn editor_open(state: &WindowState) -> bool {
    state.active_tab().is_some_and(|tab| tab.view.mode == crate::window::Mode::Editor)
}

/// Whether the reading view has a parsed document (OI-098).
fn reading_document(state: &WindowState) -> bool {
    state.active_tab().is_some_and(|tab| tab.view.mode == crate::window::Mode::Viewer && tab.view.reader.is_some())
}

fn edit_from_reading(state: &mut WindowState, tx: &mut Tx) {
    state.edit_from_reading(tx);
}

/// Not editing: Ctrl+V pastes into the editor's text there (C-11).
fn viewer_mode(state: &WindowState) -> bool {
    !editor_open(state)
}

/// The command has a file path to copy or reveal.
fn has_path_target(state: &WindowState) -> bool {
    state.copy_path_target().is_some()
}

/// OI-206: the active document is file-backed, so it can be enqueued.
fn queue_can_add(state: &WindowState) -> bool {
    state.reading_queue_target().is_some()
}

/// OI-206: the active document's path is already queued.
fn queue_can_remove(state: &WindowState) -> bool {
    state.reading_queue_target().is_some_and(|path| state.reading_queue_contains(&path))
}

/// OI-245: the active document can hold named bookmarks.
fn bookmark_document(state: &WindowState) -> bool {
    state.active_bookmark_key().is_some() && state.active_reader().is_some()
}

/// More than one tab: stepping wraps among them (C-11).
fn several_tabs(state: &WindowState) -> bool {
    state.tabs().len() > 1
}

/// A closed tab is waiting for Ctrl+Shift+T (T-07).
fn can_reopen(state: &WindowState) -> bool {
    state.can_reopen_tab()
}

fn theme_is_system(state: &WindowState) -> bool {
    state.settings_theme() == lmdv_core::ThemePref::System
}

fn theme_is_light(state: &WindowState) -> bool {
    state.settings_theme() == lmdv_core::ThemePref::Light
}

fn theme_is_sepia(state: &WindowState) -> bool {
    state.settings_theme() == lmdv_core::ThemePref::Sepia
}

fn theme_is_dark(state: &WindowState) -> bool {
    state.settings_theme() == lmdv_core::ThemePref::Dark
}

fn theme_is_black(state: &WindowState) -> bool {
    state.settings_theme() == lmdv_core::ThemePref::Black
}

/// The reading find bar can open: a viewer tab with a parsed article.
fn reader_ready(state: &WindowState) -> bool {
    state.active_tab().is_some_and(|tab| {
        tab.view.mode == crate::window::Mode::Viewer && tab.document().is_some() && tab.view.reader.is_some()
    })
}

/// The reading find bar is open.
fn reader_bar_open(state: &WindowState) -> bool {
    state.active_tab().is_some_and(|tab| tab.view.mode == crate::window::Mode::Viewer && tab.view.reader_find.open)
}

fn tab_movable(state: &WindowState) -> bool {
    state.active_tab().is_some_and(|tab| state.can_move_tab(tab.id))
}

fn tab_has_other_window(state: &WindowState) -> bool {
    tab_movable(state) && !state.window_targets().is_empty()
}

/// A table has been pointed at by its action bar and its model still matches.
fn table_selected(state: &WindowState) -> bool {
    state.table_target().is_some()
}

/// The table can open its preview: it has columns and at least one body row
/// (V-01).
fn table_can_preview(state: &WindowState) -> bool {
    state.table_target().is_some_and(|target| target.table.columns > 0 && !target.table.rows.is_empty())
}

/// A table preview is open.
fn table_preview_open(state: &WindowState) -> bool {
    state.table_preview().is_some()
}

/// The table grid editor is open.
fn table_grid_open(state: &WindowState) -> bool {
    state.table_grid().is_some()
}

/// The open preview shows a filter, applied or still in its debounce.
fn table_filter_active(state: &WindowState) -> bool {
    state
        .table_preview()
        .is_some_and(|preview| !preview.applied.trim().is_empty() || !preview.query.text.trim().is_empty())
}

/// The open preview sorts its rows.
fn table_sorted(state: &WindowState) -> bool {
    state.table_preview().is_some_and(|preview| preview.sort.is_some())
}

/// Every command in menu order.
pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "nav.back",
        title: "Back",
        category: CommandCategory::View,
        keywords: &["back", "history", "previous", "alt+left", "browser"],
        default_keys: &["Alt+Left"],
        run: nav_back,
        enabled: nav_can_back,
        checked: None,
    },
    CommandSpec {
        id: "nav.forward",
        title: "Forward",
        category: CommandCategory::View,
        keywords: &["forward", "history", "next", "alt+right", "browser"],
        default_keys: &["Alt+Right"],
        run: nav_forward,
        enabled: nav_can_forward,
        checked: None,
    },
    CommandSpec {
        id: "file.open",
        title: "Open file…",
        category: CommandCategory::File,
        keywords: &["open", "file", "markdown", "browse"],
        default_keys: &["Ctrl+O"],
        run: open_file,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "file.paste",
        title: "Paste as a new document",
        category: CommandCategory::File,
        keywords: &["paste", "clipboard", "new", "document", "markdown"],
        default_keys: &["Ctrl+V"],
        run: paste_document,
        enabled: viewer_mode,
        checked: None,
    },
    CommandSpec {
        id: "file.open-folder",
        title: "Open folder…",
        category: CommandCategory::File,
        keywords: &["open", "folder", "browse", "files", "pane"],
        default_keys: &["Ctrl+Shift+O"],
        run: open_folder,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "file.new-tab",
        title: "New tab",
        category: CommandCategory::Tab,
        keywords: &["new", "tab", "start page"],
        default_keys: &["Ctrl+T"],
        run: new_tab,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "file.new-window",
        title: "New window",
        category: CommandCategory::File,
        keywords: &["new", "window", "start page", "cascade"],
        default_keys: &["Ctrl+Shift+N"],
        run: new_window,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "tab.move-new-window",
        title: "Move to a new window",
        category: CommandCategory::Tab,
        keywords: &["move", "tab", "window", "tear", "new"],
        default_keys: &[],
        run: move_tab_new_window,
        enabled: tab_movable,
        checked: None,
    },
    CommandSpec {
        id: "tab.move-to-window",
        title: "Move tab to window…",
        category: CommandCategory::Tab,
        keywords: &["move", "tab", "window", "list", "another"],
        default_keys: &[],
        run: move_tab_to_window_menu,
        enabled: tab_has_other_window,
        checked: None,
    },
    CommandSpec {
        id: "file.close-tab",
        title: "Close tab",
        category: CommandCategory::Tab,
        keywords: &["close", "tab"],
        default_keys: &["Ctrl+W", "Ctrl+F4"],
        run: close_tab,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "tab.reopen",
        title: "Reopen closed tab",
        category: CommandCategory::Tab,
        keywords: &["reopen", "restore", "closed", "tab", "undo close"],
        default_keys: &["Ctrl+Shift+T"],
        run: reopen_tab,
        enabled: can_reopen,
        checked: None,
    },
    CommandSpec {
        id: "tab.next",
        title: "Next tab",
        category: CommandCategory::Tab,
        keywords: &["next", "tab", "cycle", "switch", "ctrl+tab"],
        default_keys: &["Ctrl+Tab", "Ctrl+PgDn"],
        run: next_tab,
        enabled: several_tabs,
        checked: None,
    },
    CommandSpec {
        id: "tab.previous",
        title: "Previous tab",
        category: CommandCategory::Tab,
        keywords: &["previous", "tab", "cycle", "switch", "back"],
        default_keys: &["Ctrl+Shift+Tab", "Ctrl+PgUp"],
        run: previous_tab,
        enabled: several_tabs,
        checked: None,
    },
    CommandSpec {
        id: "file.save",
        title: "Save",
        category: CommandCategory::File,
        keywords: &["save", "write", "disk", "ctrl+s"],
        default_keys: &["Ctrl+S"],
        run: save,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "file.save-as",
        title: "Save as…",
        category: CommandCategory::File,
        keywords: &["save", "as", "new name", "untitled", "pasted"],
        default_keys: &["Ctrl+Shift+S"],
        run: save_as,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "file.rename",
        title: "Rename or move…",
        category: CommandCategory::File,
        keywords: &["rename", "move", "file", "name", "folder", "links", "rewrite"],
        default_keys: &[],
        run: rename_document,
        enabled: file_backed_document,
        checked: None,
    },
    CommandSpec {
        id: "file.reload",
        title: "Reload from disk",
        category: CommandCategory::File,
        keywords: &["reload", "refresh", "disk", "f5"],
        default_keys: &["Ctrl+R", "F5"],
        run: reload,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "file.copy-path",
        title: "Copy path",
        category: CommandCategory::File,
        keywords: &["copy", "path", "clipboard", "file", "folder"],
        default_keys: &[],
        run: copy_path,
        enabled: has_path_target,
        checked: None,
    },
    CommandSpec {
        id: "file.reveal",
        title: "Show in folder",
        category: CommandCategory::File,
        keywords: &["reveal", "show", "folder", "file manager", "explorer", "open"],
        default_keys: &[],
        run: reveal,
        enabled: has_path_target,
        checked: None,
    },
    CommandSpec {
        id: "file.close-window",
        title: "Close window",
        category: CommandCategory::Window,
        keywords: &["close", "window", "quit"],
        default_keys: &["Ctrl+Shift+W"],
        run: close_window,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "file.quit",
        title: "Quit",
        category: CommandCategory::File,
        keywords: &["quit", "exit", "close app"],
        default_keys: &["Ctrl+Q"],
        run: quit,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "edit.toggle",
        title: "Edit document",
        category: CommandCategory::Edit,
        keywords: &["edit", "source", "write", "reading", "ctrl+e"],
        default_keys: &["Ctrl+E"],
        run: toggle_edit,
        enabled: document_open,
        checked: Some(editor_open),
    },
    CommandSpec {
        id: "edit.from-here",
        title: "Edit from here",
        category: CommandCategory::Edit,
        keywords: &["edit", "here", "reading", "anchor", "block", "source", "caret", "f2"],
        default_keys: &["F2"],
        run: edit_from_reading,
        enabled: reading_document,
        checked: None,
    },
    CommandSpec {
        id: "view.toggle-preview",
        title: "Toggle live preview",
        category: CommandCategory::View,
        keywords: &["preview", "split", "editor"],
        default_keys: &[],
        run: toggle_preview,
        enabled: editor_open,
        checked: Some(|state: &WindowState| state.editor.preview_visible),
    },
    CommandSpec {
        id: "view.present",
        title: "Present slides",
        category: CommandCategory::View,
        keywords: &["present", "presentation", "slides", "fullscreen", "full screen"],
        default_keys: &[],
        run: present,
        enabled: reader_ready,
        checked: None,
    },
    CommandSpec {
        id: "view.focus-mode",
        title: "Typewriter / focus mode",
        category: CommandCategory::View,
        keywords: &["focus", "typewriter", "dim", "distraction", "reading", "centre"],
        default_keys: &[],
        run: toggle_focus_mode,
        enabled: always,
        checked: Some(|state: &WindowState| state.focus_enabled()),
    },
    CommandSpec {
        id: "edit.find",
        title: "Find",
        category: CommandCategory::Edit,
        keywords: &["find", "search", "query", "ctrl+f"],
        default_keys: &["Ctrl+F"],
        run: find,
        enabled: editor_open,
        checked: Some(|state: &WindowState| state.find_bar_visible()),
    },
    CommandSpec {
        id: "edit.replace",
        title: "Find and replace",
        category: CommandCategory::Edit,
        keywords: &["replace", "find", "search", "ctrl+h"],
        default_keys: &["Ctrl+H"],
        run: replace,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| {
                tab.view.find_bar.open && tab.view.editor.as_ref().is_some_and(|e| e.find.replace_open)
            })
        }),
    },
    CommandSpec {
        id: "edit.bulk-replace",
        title: "Replace in folder…",
        category: CommandCategory::Edit,
        keywords: &["bulk", "replace", "folder", "files", "preview", "all"],
        default_keys: &[],
        run: bulk_replace,
        enabled: has_browser_root,
        checked: Some(|state: &WindowState| state.bulk_dialog_open()),
    },
    CommandSpec {
        id: "edit.find-next",
        title: "Next match",
        category: CommandCategory::Edit,
        keywords: &["find", "next", "match", "f3"],
        default_keys: &["F3"],
        run: find_next,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.find-previous",
        title: "Previous match",
        category: CommandCategory::Edit,
        keywords: &["find", "previous", "match", "shift+f3"],
        default_keys: &["Shift+F3"],
        run: find_previous,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.goto-line",
        title: "Go to line",
        category: CommandCategory::Edit,
        keywords: &["go", "line", "jump", "ctrl+g"],
        default_keys: &["Ctrl+G", "Ctrl+Alt+G"],
        run: goto_line_command,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.replace-current",
        title: "Replace",
        category: CommandCategory::Edit,
        keywords: &["replace", "one", "current", "match"],
        default_keys: &[],
        run: replace_current,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.replace-all",
        title: "Replace all",
        category: CommandCategory::Edit,
        keywords: &["replace", "all", "matches"],
        default_keys: &[],
        run: replace_all,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.find-case",
        title: "Match case",
        category: CommandCategory::Edit,
        keywords: &["find", "case", "sensitive"],
        default_keys: &[],
        run: toggle_find_case,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().and_then(|tab| tab.view.editor.as_ref()).is_some_and(|editor| editor.find.case_sensitive)
        }),
    },
    CommandSpec {
        id: "edit.find-whole-word",
        title: "Whole word",
        category: CommandCategory::Edit,
        keywords: &["find", "whole", "word"],
        default_keys: &[],
        run: toggle_find_whole_word,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().and_then(|tab| tab.view.editor.as_ref()).is_some_and(|editor| editor.find.whole_word)
        }),
    },
    CommandSpec {
        id: "edit.find-regex",
        title: "Regexp",
        category: CommandCategory::Edit,
        keywords: &["find", "regex", "regular", "expression"],
        default_keys: &[],
        run: toggle_find_regex,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().and_then(|tab| tab.view.editor.as_ref()).is_some_and(|editor| editor.find.regex)
        }),
    },
    CommandSpec {
        id: "find.open",
        title: "Find in document",
        category: CommandCategory::Edit,
        keywords: &["find", "search", "reading", "viewer", "ctrl+f"],
        // Ctrl+F is shared with `edit.find`: the two are context-exclusive, so
        // the key router picks the enabled one (viewer here, editor there).
        default_keys: &["Ctrl+F"],
        run: reader_find_open,
        enabled: reader_ready,
        checked: Some(reader_bar_open),
    },
    CommandSpec {
        id: "find.next",
        title: "Next match in document",
        category: CommandCategory::Edit,
        keywords: &["find", "next", "match", "reading", "viewer"],
        default_keys: &[],
        run: reader_find_next,
        enabled: reader_bar_open,
        checked: None,
    },
    CommandSpec {
        id: "find.prev",
        title: "Previous match in document",
        category: CommandCategory::Edit,
        keywords: &["find", "previous", "match", "reading", "viewer"],
        default_keys: &[],
        run: reader_find_previous,
        enabled: reader_bar_open,
        checked: None,
    },
    CommandSpec {
        id: "find.close",
        title: "Close find",
        category: CommandCategory::Edit,
        keywords: &["find", "close", "reading", "viewer"],
        default_keys: &[],
        run: reader_find_close,
        enabled: reader_bar_open,
        checked: None,
    },
    CommandSpec {
        id: "find.whole-word",
        title: "Whole word in document",
        category: CommandCategory::Edit,
        keywords: &["find", "whole", "word", "reading", "viewer", "match"],
        default_keys: &[],
        run: reader_find_whole_word,
        enabled: reader_bar_open,
        checked: Some(|state: &WindowState| {
            state
                .active_tab()
                .is_some_and(|tab| tab.view.mode == crate::window::Mode::Viewer && tab.view.reader_find.whole_word)
        }),
    },
    CommandSpec {
        id: "find.regex",
        title: "Regular expression in document",
        category: CommandCategory::Edit,
        keywords: &["find", "regex", "regular", "expression", "reading", "viewer"],
        default_keys: &[],
        run: reader_find_regex,
        enabled: reader_bar_open,
        checked: Some(|state: &WindowState| {
            state
                .active_tab()
                .is_some_and(|tab| tab.view.mode == crate::window::Mode::Viewer && tab.view.reader_find.regex)
        }),
    },
    CommandSpec {
        id: "edit.bold",
        title: "Bold",
        category: CommandCategory::Edit,
        keywords: &["bold", "strong", "format", "ctrl+b"],
        default_keys: &[],
        run: bold,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).bold)
        }),
    },
    CommandSpec {
        id: "edit.italic",
        title: "Italic",
        category: CommandCategory::Edit,
        keywords: &["italic", "emphasis", "format", "ctrl+i"],
        default_keys: &[],
        run: italic,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).italic)
        }),
    },
    CommandSpec {
        id: "edit.strike",
        title: "Strikethrough",
        category: CommandCategory::Edit,
        keywords: &["strike", "strikethrough", "format"],
        default_keys: &["Ctrl+Shift+X"],
        run: strike,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).strike)
        }),
    },
    CommandSpec {
        id: "edit.code",
        title: "Inline code",
        category: CommandCategory::Edit,
        keywords: &["code", "inline", "monospace", "format"],
        default_keys: &["Ctrl+Shift+M"],
        run: inline_code,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).code)
        }),
    },
    CommandSpec {
        id: "edit.link",
        title: "Insert link",
        category: CommandCategory::Edit,
        keywords: &["link", "url", "format", "ctrl+k"],
        default_keys: &["Ctrl+K"],
        run: link,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.heading-1",
        title: "Heading 1",
        category: CommandCategory::Edit,
        keywords: &["heading", "h1", "title", "format"],
        default_keys: &["Ctrl+1"],
        run: heading_1,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).heading == 1)
        }),
    },
    CommandSpec {
        id: "edit.heading-2",
        title: "Heading 2",
        category: CommandCategory::Edit,
        keywords: &["heading", "h2", "subtitle", "format"],
        default_keys: &["Ctrl+2"],
        run: heading_2,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).heading == 2)
        }),
    },
    CommandSpec {
        id: "edit.heading-3",
        title: "Heading 3",
        category: CommandCategory::Edit,
        keywords: &["heading", "h3", "format"],
        default_keys: &["Ctrl+3"],
        run: heading_3,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).heading == 3)
        }),
    },
    CommandSpec {
        id: "edit.paragraph",
        title: "Normal text",
        category: CommandCategory::Edit,
        keywords: &["paragraph", "normal", "text", "format"],
        default_keys: &[],
        run: paragraph,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).heading == 0)
        }),
    },
    CommandSpec {
        id: "edit.list-bullet",
        title: "Bulleted list",
        category: CommandCategory::Edit,
        keywords: &["bullet", "unordered", "list", "format"],
        default_keys: &[],
        run: list_bullet,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).bullet)
        }),
    },
    CommandSpec {
        id: "edit.list-ordered",
        title: "Numbered list",
        category: CommandCategory::Edit,
        keywords: &["ordered", "numbered", "list", "format"],
        default_keys: &[],
        run: list_ordered,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).ordered)
        }),
    },
    CommandSpec {
        id: "edit.list-task",
        title: "Task list",
        category: CommandCategory::Edit,
        keywords: &["task", "todo", "checkbox", "list", "format"],
        default_keys: &[],
        run: list_task,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).task)
        }),
    },
    CommandSpec {
        id: "edit.quote",
        title: "Quote",
        category: CommandCategory::Edit,
        keywords: &["quote", "blockquote", "citation", "format"],
        default_keys: &[],
        run: quote,
        enabled: editor_open,
        checked: Some(|state: &WindowState| {
            state.active_tab().is_some_and(|tab| crate::edit_ui::format_state(tab).quote)
        }),
    },
    CommandSpec {
        id: "edit.insert-table",
        title: "Table",
        category: CommandCategory::Edit,
        keywords: &["table", "grid", "columns", "rows", "insert"],
        default_keys: &[],
        run: insert_table,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.insert-mermaid",
        title: "Mermaid diagram",
        category: CommandCategory::Edit,
        keywords: &["mermaid", "diagram", "flowchart", "insert"],
        default_keys: &[],
        run: insert_mermaid,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.insert-math",
        title: "Formula block",
        category: CommandCategory::Edit,
        keywords: &["math", "formula", "latex", "insert"],
        default_keys: &[],
        run: insert_math,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.insert-code-block",
        title: "Code block",
        category: CommandCategory::Edit,
        keywords: &["code", "fence", "snippet", "insert"],
        default_keys: &[],
        run: insert_code_block,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.insert-note",
        title: "Note callout",
        category: CommandCategory::Edit,
        keywords: &["note", "callout", "alert", "insert"],
        default_keys: &[],
        run: insert_note,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.insert-tip",
        title: "Tip callout",
        category: CommandCategory::Edit,
        keywords: &["tip", "callout", "alert", "insert"],
        default_keys: &[],
        run: insert_tip,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.insert-warning",
        title: "Warning callout",
        category: CommandCategory::Edit,
        keywords: &["warning", "callout", "alert", "insert"],
        default_keys: &[],
        run: insert_warning,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.insert-divider",
        title: "Divider",
        category: CommandCategory::Edit,
        keywords: &["divider", "rule", "separator", "insert"],
        default_keys: &[],
        run: insert_divider,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.comment",
        title: "Comment line",
        category: CommandCategory::Edit,
        keywords: &["comment", "html", "format"],
        default_keys: &["Ctrl+/"],
        run: comment,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.move-line-up",
        title: "Move line up",
        category: CommandCategory::Edit,
        keywords: &["move", "line", "up"],
        default_keys: &[],
        run: move_line_up,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.move-line-down",
        title: "Move line down",
        category: CommandCategory::Edit,
        keywords: &["move", "line", "down"],
        default_keys: &[],
        run: move_line_down,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.duplicate-line",
        title: "Duplicate line",
        category: CommandCategory::Edit,
        keywords: &["duplicate", "copy", "line"],
        default_keys: &[],
        run: duplicate_line,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.delete-line",
        title: "Delete line",
        category: CommandCategory::Edit,
        keywords: &["delete", "line"],
        default_keys: &[],
        run: delete_line,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.select-line",
        title: "Select line",
        category: CommandCategory::Edit,
        keywords: &["select", "line"],
        default_keys: &[],
        run: select_line,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.title-case",
        title: "Title Case",
        category: CommandCategory::Edit,
        keywords: &["title", "case", "capitalize", "transform", "selection"],
        default_keys: &[],
        run: text_title_case,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.uppercase",
        title: "UPPERCASE",
        category: CommandCategory::Edit,
        keywords: &["upper", "case", "capital", "transform", "selection"],
        default_keys: &[],
        run: text_uppercase,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.lowercase",
        title: "lowercase",
        category: CommandCategory::Edit,
        keywords: &["lower", "case", "transform", "selection"],
        default_keys: &[],
        run: text_lowercase,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.sort-lines",
        title: "Sort lines",
        category: CommandCategory::Edit,
        keywords: &["sort", "lines", "order", "transform", "selection"],
        default_keys: &[],
        run: text_sort_lines,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.dedupe-lines",
        title: "Remove duplicate lines",
        category: CommandCategory::Edit,
        keywords: &["dedupe", "duplicate", "unique", "lines", "transform", "selection"],
        default_keys: &[],
        run: text_dedupe_lines,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.toggle-task",
        title: "Toggle task checkbox",
        category: CommandCategory::Edit,
        keywords: &["task", "checkbox", "todo", "toggle", "transform", "selection"],
        default_keys: &[],
        run: text_toggle_task,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.renumber-list",
        title: "Renumber ordered list",
        category: CommandCategory::Edit,
        keywords: &["renumber", "ordered", "list", "number", "transform", "selection"],
        default_keys: &[],
        run: text_renumber_list,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "edit.extract-selection",
        title: "Extract selection to new document",
        category: CommandCategory::Edit,
        keywords: &["extract", "selection", "new", "document", "link", "transform"],
        default_keys: &[],
        run: extract_selection,
        enabled: editor_open,
        checked: None,
    },
    CommandSpec {
        id: "view.toggle-browser",
        title: "Toggle file browser",
        category: CommandCategory::View,
        keywords: &["sidebar", "files", "browser", "tree", "pane"],
        default_keys: &["Ctrl+B"],
        run: toggle_browser,
        enabled: always,
        checked: Some(browser_open),
    },
    CommandSpec {
        id: "view.toggle-outline",
        title: "Toggle outline",
        category: CommandCategory::View,
        keywords: &["outline", "toc", "headings", "inspector", "pane"],
        default_keys: &["Ctrl+I"],
        run: toggle_outline,
        enabled: always,
        checked: Some(outline_open),
    },
    CommandSpec {
        id: "view.browser-wider",
        title: "Wider file browser",
        category: CommandCategory::View,
        keywords: &["pane", "browser", "tree", "width", "wider", "resize", "sidebar"],
        default_keys: &[],
        run: browser_wider,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "view.browser-narrower",
        title: "Narrower file browser",
        category: CommandCategory::View,
        keywords: &["pane", "browser", "tree", "width", "narrower", "resize", "sidebar"],
        default_keys: &[],
        run: browser_narrower,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "view.browser-width-default",
        title: "Default file-browser width",
        category: CommandCategory::View,
        keywords: &["pane", "browser", "tree", "width", "default", "reset", "resize"],
        default_keys: &[],
        run: browser_default_width,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "view.browser-width-max",
        title: "Widest file browser",
        category: CommandCategory::View,
        keywords: &["pane", "browser", "tree", "width", "max", "widest", "resize"],
        default_keys: &[],
        run: browser_max_width,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "view.outline-wider",
        title: "Wider outline",
        category: CommandCategory::View,
        keywords: &["pane", "outline", "toc", "width", "wider", "resize", "inspector"],
        default_keys: &[],
        run: outline_wider,
        enabled: |state: &WindowState| state.has_active_headings(),
        checked: None,
    },
    CommandSpec {
        id: "view.outline-narrower",
        title: "Narrower outline",
        category: CommandCategory::View,
        keywords: &["pane", "outline", "toc", "width", "narrower", "resize", "inspector"],
        default_keys: &[],
        run: outline_narrower,
        enabled: |state: &WindowState| state.has_active_headings(),
        checked: None,
    },
    CommandSpec {
        id: "view.outline-width-default",
        title: "Default outline width",
        category: CommandCategory::View,
        keywords: &["pane", "outline", "toc", "width", "default", "reset", "resize"],
        default_keys: &[],
        run: outline_default_width,
        enabled: |state: &WindowState| state.has_active_headings(),
        checked: None,
    },
    CommandSpec {
        id: "view.outline-width-max",
        title: "Widest outline",
        category: CommandCategory::View,
        keywords: &["pane", "outline", "toc", "width", "max", "widest", "resize"],
        default_keys: &[],
        run: outline_max_width,
        enabled: |state: &WindowState| state.has_active_headings(),
        checked: None,
    },
    CommandSpec {
        id: "view.pin",
        title: "Keep on top",
        category: CommandCategory::View,
        keywords: &["pin", "always on top", "window", "float", "above"],
        default_keys: &[],
        run: toggle_pin,
        enabled: always,
        checked: Some(|state: &WindowState| state.pinned),
    },
    CommandSpec {
        id: "browser.up",
        title: "Go to parent folder",
        category: CommandCategory::View,
        keywords: &["up", "parent", "folder", "browser", "tree", "back"],
        default_keys: &[],
        run: browser_up,
        enabled: |state: &WindowState| state.browser_can_go_up(),
        checked: None,
    },
    CommandSpec {
        id: "browser.search",
        title: "Search the folder…",
        category: CommandCategory::View,
        keywords: &["search", "find", "folder", "files", "tree"],
        default_keys: &["Ctrl+Shift+F"],
        run: folder_search,
        enabled: always,
        checked: Some(browser_open),
    },
    CommandSpec {
        id: "browser.git-status",
        title: "Refresh Git status",
        category: CommandCategory::View,
        keywords: &["git", "status", "modified", "staged", "untracked", "folder", "browser"],
        default_keys: &[],
        run: browser_git_status,
        enabled: browser_root_open,
        checked: None,
    },
    CommandSpec {
        id: "git.diff-head",
        title: "Diff against HEAD",
        category: CommandCategory::View,
        keywords: &["git", "diff", "head", "commit", "compare", "version"],
        default_keys: &[],
        run: git_diff_head,
        enabled: document_file_open,
        checked: None,
    },
    CommandSpec {
        id: "help.keys",
        title: "Keyboard shortcuts",
        category: CommandCategory::Help,
        keywords: &["help", "keys", "shortcuts", "keyboard"],
        default_keys: &["?"],
        run: help_keys,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "app.help",
        title: "Help",
        category: CommandCategory::Help,
        keywords: &["help", "guide", "documentation", "keys"],
        default_keys: &["F1"],
        run: open_help,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "app.settings",
        title: "Settings…",
        category: CommandCategory::Settings,
        keywords: &["settings", "preferences", "options", "theme", "font", "size", "language", "appearance", "editor"],
        default_keys: &["Ctrl+,"],
        run: open_settings,
        enabled: always,
        checked: Some(|state: &WindowState| state.settings_is_open()),
    },
    CommandSpec {
        id: "app.reader-larger",
        title: "Larger text",
        category: CommandCategory::Settings,
        keywords: &["larger", "bigger", "text", "size", "zoom", "reader"],
        default_keys: &["Ctrl+="],
        run: larger_text,
        enabled: |state: &WindowState| state.can_grow_reader(),
        checked: None,
    },
    CommandSpec {
        id: "app.reader-smaller",
        title: "Smaller text",
        category: CommandCategory::Settings,
        keywords: &["smaller", "text", "size", "zoom", "reader"],
        default_keys: &["Ctrl+-"],
        run: smaller_text,
        enabled: |state: &WindowState| state.can_shrink_reader(),
        checked: None,
    },
    CommandSpec {
        id: "app.reader-size-reset",
        title: "Reset text size",
        category: CommandCategory::Settings,
        keywords: &["reset", "size", "text", "default", "reader"],
        default_keys: &["Ctrl+0"],
        run: reset_text_size,
        enabled: |state: &WindowState| state.shared().prefs().reader.size != lmdv_core::DEFAULT_READER_SIZE,
        checked: None,
    },
    CommandSpec {
        id: "app.theme-cycle",
        title: "Cycle theme",
        category: CommandCategory::Settings,
        keywords: &["theme", "dark", "light", "sepia", "black", "system", "auto", "cycle"],
        default_keys: &[],
        run: cycle_theme,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "theme.system",
        title: "Theme: System",
        category: CommandCategory::Settings,
        keywords: &["theme", "system", "auto", "appearance"],
        default_keys: &[],
        run: theme_system,
        enabled: always,
        checked: Some(theme_is_system),
    },
    CommandSpec {
        id: "theme.light",
        title: "Theme: Light",
        category: CommandCategory::Settings,
        keywords: &["theme", "light", "appearance"],
        default_keys: &[],
        run: theme_light,
        enabled: always,
        checked: Some(theme_is_light),
    },
    CommandSpec {
        id: "theme.sepia",
        title: "Theme: Sepia",
        category: CommandCategory::Settings,
        keywords: &["theme", "sepia", "warm", "paper", "appearance"],
        default_keys: &[],
        run: theme_sepia,
        enabled: always,
        checked: Some(theme_is_sepia),
    },
    CommandSpec {
        id: "theme.dark",
        title: "Theme: Dark",
        category: CommandCategory::Settings,
        keywords: &["theme", "dark", "appearance"],
        default_keys: &[],
        run: theme_dark,
        enabled: always,
        checked: Some(theme_is_dark),
    },
    CommandSpec {
        id: "theme.black",
        title: "Theme: Black",
        category: CommandCategory::Settings,
        keywords: &["theme", "black", "oled", "appearance"],
        default_keys: &[],
        run: theme_black,
        enabled: always,
        checked: Some(theme_is_black),
    },
    CommandSpec {
        id: "app.reading-settings",
        title: "Reading settings",
        category: CommandCategory::Settings,
        keywords: &["reading", "settings", "size", "font", "spacing", "theme", "width"],
        default_keys: &[],
        run: reading_settings,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "share.menu",
        title: "Share…",
        category: CommandCategory::Export,
        keywords: &["share", "export", "pdf", "html", "docx", "print"],
        default_keys: &["Ctrl+Shift+E"],
        run: share_menu,
        enabled: document_open,
        checked: Some(|state: &WindowState| state.share.menu_open),
    },
    CommandSpec {
        id: "share.copy-rich",
        title: "Copy as rich text",
        category: CommandCategory::Export,
        keywords: &["copy", "rich", "html", "clipboard"],
        default_keys: &["Ctrl+Shift+C"],
        run: share_copy_rich,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "share.print",
        title: "Print…",
        category: CommandCategory::Export,
        keywords: &["print", "pdf", "paper"],
        default_keys: &["Ctrl+P"],
        run: share_print,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "share.pdf",
        title: "Save as PDF",
        category: CommandCategory::Export,
        keywords: &["pdf", "export", "save", "print"],
        default_keys: &[],
        run: share_pdf,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "share.toggle-break-h1",
        title: "New page at every heading 1",
        category: CommandCategory::Export,
        keywords: &["page", "break", "heading", "print", "pdf"],
        default_keys: &[],
        run: share_break_h1,
        enabled: document_open,
        checked: Some(|state: &WindowState| state.shared().prefs().print_break_h1),
    },
    CommandSpec {
        id: "share.export-html",
        title: "Export as HTML",
        category: CommandCategory::Export,
        keywords: &["html", "export", "web", "browser"],
        default_keys: &[],
        run: share_html,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "share.export-docx",
        title: "Export as DOCX",
        category: CommandCategory::Export,
        keywords: &["docx", "word", "export", "office"],
        default_keys: &[],
        run: share_docx,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "share.export-epub",
        title: "Export as EPUB",
        category: CommandCategory::Export,
        keywords: &["epub", "ebook", "export", "save", "offline"],
        default_keys: &[],
        run: share_epub,
        enabled: document_open,
        checked: None,
    },
    CommandSpec {
        id: "table.copy",
        title: "Copy table (for Excel)",
        category: CommandCategory::View,
        keywords: &["table", "copy", "tsv", "excel", "spreadsheet", "clipboard"],
        default_keys: &[],
        run: table_copy,
        enabled: table_selected,
        checked: None,
    },
    CommandSpec {
        id: "table.preview",
        title: "Open table preview",
        category: CommandCategory::View,
        keywords: &["table", "preview", "zoom", "filter", "sort", "full window"],
        default_keys: &[],
        run: table_preview,
        enabled: table_can_preview,
        checked: Some(table_preview_open),
    },
    CommandSpec {
        id: "table.edit",
        title: "Edit table",
        category: CommandCategory::View,
        keywords: &["table", "edit", "grid", "cells", "spreadsheet", "markdown"],
        default_keys: &[],
        run: table_edit,
        enabled: table_selected,
        checked: Some(table_grid_open),
    },
    CommandSpec {
        id: "table.filter-reset",
        title: "Clear the table filter",
        category: CommandCategory::View,
        keywords: &["table", "filter", "clear", "rows", "preview"],
        default_keys: &[],
        run: table_filter_reset,
        enabled: table_filter_active,
        checked: None,
    },
    CommandSpec {
        id: "table.sort-reset",
        title: "Restore the table's row order",
        category: CommandCategory::View,
        keywords: &["table", "sort", "order", "reset", "preview"],
        default_keys: &[],
        run: table_sort_reset,
        enabled: table_sorted,
        checked: None,
    },
    CommandSpec {
        id: "file.new-from-template",
        title: "New from template…",
        category: CommandCategory::File,
        keywords: &["new", "template", "blank", "meeting", "journal", "brief"],
        default_keys: &[],
        run: new_from_template,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "view.task-inbox",
        title: "Task inbox",
        category: CommandCategory::View,
        keywords: &["task", "todo", "checkbox", "checklist", "inbox", "all"],
        default_keys: &[],
        run: task_inbox,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "view.copy-anchor-link",
        title: "Copy link to this section",
        category: CommandCategory::View,
        keywords: &["copy", "link", "anchor", "heading", "section"],
        default_keys: &[],
        run: copy_anchor_link,
        enabled: reading_document,
        checked: None,
    },
    CommandSpec {
        id: "view.queue-add",
        title: "Add to reading queue",
        category: CommandCategory::View,
        keywords: &["queue", "reading", "list", "add", "later"],
        default_keys: &[],
        run: queue_add,
        enabled: queue_can_add,
        checked: None,
    },
    CommandSpec {
        id: "view.queue-remove",
        title: "Remove from reading queue",
        category: CommandCategory::View,
        keywords: &["queue", "reading", "list", "remove", "later"],
        default_keys: &[],
        run: queue_remove,
        enabled: queue_can_remove,
        checked: None,
    },
    CommandSpec {
        id: "view.queue-next",
        title: "Open next unread",
        category: CommandCategory::View,
        keywords: &["queue", "reading", "next", "unread", "open"],
        default_keys: &[],
        run: queue_next,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "bookmark.add",
        title: "Add bookmark…",
        category: CommandCategory::View,
        keywords: &["bookmark", "mark", "position", "name", "remember", "document"],
        default_keys: &[],
        run: bookmark_add,
        enabled: bookmark_document,
        checked: None,
    },
    CommandSpec {
        id: "bookmark.jump",
        title: "Go to bookmark…",
        category: CommandCategory::View,
        keywords: &["bookmark", "jump", "go", "position", "navigation"],
        default_keys: &[],
        run: bookmark_jump,
        enabled: bookmark_document,
        checked: None,
    },
    CommandSpec {
        id: "bookmark.delete",
        title: "Delete bookmark…",
        category: CommandCategory::View,
        keywords: &["bookmark", "delete", "remove", "position"],
        default_keys: &[],
        run: bookmark_delete,
        enabled: bookmark_document,
        checked: None,
    },
    CommandSpec {
        id: "bookmark.list",
        title: "Bookmarks",
        category: CommandCategory::View,
        keywords: &["bookmark", "list", "positions", "outline", "document"],
        default_keys: &[],
        run: bookmark_list,
        enabled: bookmark_document,
        checked: None,
    },
    CommandSpec {
        id: "view.backlinks",
        title: "Backlinks",
        category: CommandCategory::View,
        keywords: &["backlinks", "references", "links", "incoming", "who links here"],
        default_keys: &["Ctrl+Shift+B"],
        run: backlinks,
        enabled: reader_ready,
        checked: None,
    },
    CommandSpec {
        id: "view.content-search",
        title: "Search in open documents…",
        category: CommandCategory::View,
        keywords: &["search", "find", "all", "open", "documents", "tabs", "text"],
        default_keys: &["Ctrl+Shift+J"],
        run: content_search,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "workspace.save",
        title: "Save workspace…",
        category: CommandCategory::File,
        keywords: &["workspace", "save", "tabs", "set", "name"],
        default_keys: &[],
        run: workspace_save,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "workspace.restore",
        title: "Restore workspace…",
        category: CommandCategory::File,
        keywords: &["workspace", "restore", "open", "tabs", "set"],
        default_keys: &[],
        run: workspace_restore,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "workspace.delete",
        title: "Delete workspace…",
        category: CommandCategory::File,
        keywords: &["workspace", "delete", "remove", "tabs", "set"],
        default_keys: &[],
        run: workspace_delete,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "table.tools",
        title: "Table tools…",
        category: CommandCategory::View,
        keywords: &["table", "tools", "sort", "column", "transpose", "tsv", "csv", "export"],
        default_keys: &[],
        run: table_tools,
        enabled: table_selected,
        checked: None,
    },
    CommandSpec {
        id: "view.compare",
        title: "Compare two tabs…",
        category: CommandCategory::View,
        keywords: &["compare", "diff", "tabs", "documents", "side by side", "changes"],
        default_keys: &[],
        run: compare_tabs,
        enabled: can_compare,
        checked: None,
    },
    CommandSpec {
        id: "view.annotate",
        title: "Annotate selection",
        category: CommandCategory::View,
        keywords: &["annotate", "note", "comment", "selection", "highlight", "sidecar"],
        default_keys: &[],
        run: annotate,
        enabled: can_annotate,
        checked: None,
    },
    CommandSpec {
        id: "view.export-annotations",
        title: "Export annotations as Markdown",
        category: CommandCategory::Export,
        keywords: &["export", "annotations", "notes", "markdown", "sidecar"],
        default_keys: &[],
        run: export_annotations,
        enabled: has_annotations,
        checked: None,
    },
    CommandSpec {
        id: "view.diagnostics",
        title: "Check document…",
        category: CommandCategory::View,
        keywords: &["diagnostics", "check", "issues", "links", "slugs", "footnotes", "assets"],
        default_keys: &[],
        run: diagnostics,
        enabled: always,
        checked: None,
    },
    CommandSpec {
        id: "view.snapshot-history",
        title: "Version history…",
        category: CommandCategory::File,
        keywords: &["history", "versions", "snapshots", "restore", "previous", "revert"],
        default_keys: &[],
        run: snapshot_history,
        enabled: always,
        checked: None,
    },
];

/// Looks a command up by id.
pub fn lookup_command(id: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|command| command.id == id)
}

/// The commands that exist only while editing: the palette tags them “Editor”
/// and `edit.toggle` (which enters the editor) is not one of them (C-11).
pub fn is_editor_command(id: &str) -> bool {
    matches!(
        id,
        "edit.find"
            | "edit.replace"
            | "edit.find-next"
            | "edit.find-previous"
            | "edit.goto-line"
            | "edit.replace-current"
            | "edit.replace-all"
            | "edit.find-case"
            | "edit.find-whole-word"
            | "edit.find-regex"
            | "edit.bold"
            | "edit.italic"
            | "edit.strike"
            | "edit.code"
            | "edit.link"
            | "edit.heading-1"
            | "edit.heading-2"
            | "edit.heading-3"
            | "edit.paragraph"
            | "edit.list-bullet"
            | "edit.list-ordered"
            | "edit.list-task"
            | "edit.quote"
            | "edit.insert-table"
            | "edit.insert-mermaid"
            | "edit.insert-math"
            | "edit.insert-code-block"
            | "edit.insert-note"
            | "edit.insert-tip"
            | "edit.insert-warning"
            | "edit.insert-divider"
            | "edit.comment"
            | "edit.move-line-up"
            | "edit.move-line-down"
            | "edit.duplicate-line"
            | "edit.delete-line"
            | "edit.select-line"
            | "edit.title-case"
            | "edit.uppercase"
            | "edit.lowercase"
            | "edit.sort-lines"
            | "edit.dedupe-lines"
            | "edit.toggle-task"
            | "edit.renumber-list"
            | "edit.extract-selection"
    )
}

/// The theme a `theme.*` command chooses, if it is one (C-11's five themes).
pub fn theme_command(id: &str) -> Option<lmdv_core::ThemePref> {
    match id {
        "theme.system" => Some(lmdv_core::ThemePref::System),
        "theme.light" => Some(lmdv_core::ThemePref::Light),
        "theme.sepia" => Some(lmdv_core::ThemePref::Sepia),
        "theme.dark" => Some(lmdv_core::ThemePref::Dark),
        "theme.black" => Some(lmdv_core::ThemePref::Black),
        _ => None,
    }
}

/// A command's title in the UI language, or its English title when the
/// catalogs have no message for it (C-03).
///
/// The catalog strings the toolbar and menus wear keep their shortcut in
/// parentheses (`Save (Ctrl+S)`); a palette row draws the shortcut in its own
/// column, so it is cut here.
pub fn command_title(state: &WindowState, command: &CommandSpec) -> String {
    if let Some(theme) = theme_command(command.id) {
        return lmdv_i18n::t!("pal.theme", "name" => crate::settings::theme_label(theme));
    }
    let message: &'static str = match command.id {
        "nav.back" => lmdv_i18n::t!("ctx.back"),
        "nav.forward" => lmdv_i18n::t!("ctx.forward"),
        "file.open" => lmdv_i18n::t!("empty.open"),
        "file.paste" => lmdv_i18n::t!("keys.paste"),
        "file.copy-path" => lmdv_i18n::t!("file.copyPath"),
        "file.reveal" => lmdv_i18n::t!("file.reveal"),
        "file.open-folder" => lmdv_i18n::t!("browser.openFolder"),
        "file.new-tab" => lmdv_i18n::t!("tab.newTab"),
        "file.new-window" => lmdv_i18n::t!("keys.newWindow"),
        "file.quit" => lmdv_i18n::t!("cmd.quit"),
        "tab.move-new-window" => lmdv_i18n::t!("tab.moveToWindow"),
        "tab.move-to-window" => lmdv_i18n::t!("tab.moveToWindowMenu"),
        "tab.reopen" => lmdv_i18n::t!("tab.reopen"),
        "tab.next" => lmdv_i18n::t!("pal.nextTab"),
        "tab.previous" => lmdv_i18n::t!("pal.prevTab"),
        "file.close-tab" => lmdv_i18n::t!("tab.closeTab"),
        "file.save" => lmdv_i18n::t!("toolbar.save"),
        "file.save-as" => lmdv_i18n::t!("tab.saveAs"),
        "file.rename" => lmdv_i18n::t!("cmd.rename"),
        "file.reload" => lmdv_i18n::t!("keys.reload"),
        "file.close-window" => lmdv_i18n::t!("keys.closeWindow"),
        // The command's label follows the mode it switches to (E-01).
        "edit.toggle" => {
            if command.checked.is_some_and(|checked| checked(state)) {
                lmdv_i18n::t!("toolbar.read")
            } else {
                lmdv_i18n::t!("toolbar.edit")
            }
        }
        "edit.find" => lmdv_i18n::t!("keys.find"),
        "edit.from-here" => lmdv_i18n::t!("ctx.editHere"),
        "edit.replace" => lmdv_i18n::t!("cmd.find"),
        "edit.bulk-replace" => lmdv_i18n::t!("cmd.bulkReplace"),
        "edit.find-next" => lmdv_i18n::t!("cmd.findNext"),
        "edit.find-previous" => lmdv_i18n::t!("cmd.findPrev"),
        "edit.replace-current" => lmdv_i18n::t!("cm.replaceOne"),
        "edit.replace-all" => lmdv_i18n::t!("cm.replaceAll"),
        "edit.find-case" => lmdv_i18n::t!("cm.matchCase"),
        "edit.find-whole-word" => lmdv_i18n::t!("cm.byWord"),
        "edit.find-regex" => lmdv_i18n::t!("cm.regexp"),
        "find.next" => lmdv_i18n::t!("cmd.findNextDocument"),
        "find.prev" => lmdv_i18n::t!("cmd.findPrevDocument"),
        "find.close" => lmdv_i18n::t!("cmd.closeFind"),
        "find.whole-word" => lmdv_i18n::t!("cmd.findWholeWordDocument"),
        "find.regex" => lmdv_i18n::t!("cmd.findRegexDocument"),
        "edit.goto-line" => lmdv_i18n::t!("keys.gotoLine"),
        "find.open" => lmdv_i18n::t!("ctx.findInDoc"),
        "edit.bold" => lmdv_i18n::t!("cmd.bold"),
        "edit.italic" => lmdv_i18n::t!("cmd.italic"),
        "edit.strike" => lmdv_i18n::t!("cmd.strike"),
        "edit.code" => lmdv_i18n::t!("cmd.code"),
        "edit.link" => lmdv_i18n::t!("cmd.insertLink"),
        "edit.heading-1" => lmdv_i18n::t!("cmd.h1"),
        "edit.heading-2" => lmdv_i18n::t!("cmd.h2"),
        "edit.heading-3" => lmdv_i18n::t!("cmd.h3"),
        "edit.paragraph" => lmdv_i18n::t!("cmd.paragraph"),
        "edit.list-bullet" => lmdv_i18n::t!("cmd.bullet"),
        "edit.list-ordered" => lmdv_i18n::t!("cmd.ordered"),
        "edit.list-task" => lmdv_i18n::t!("cmd.task"),
        "edit.quote" => lmdv_i18n::t!("cmd.quote"),
        "edit.insert-table" => lmdv_i18n::t!("cmd.table"),
        "edit.insert-mermaid" => lmdv_i18n::t!("cmd.mermaid"),
        "edit.insert-math" => lmdv_i18n::t!("cmd.math"),
        "edit.insert-code-block" => lmdv_i18n::t!("cmd.codeblock"),
        "edit.insert-note" => lmdv_i18n::t!("cmd.note"),
        "edit.insert-tip" => lmdv_i18n::t!("cmd.tip"),
        "edit.insert-warning" => lmdv_i18n::t!("cmd.warning"),
        "edit.insert-divider" => lmdv_i18n::t!("cmd.divider"),
        "edit.comment" => lmdv_i18n::t!("cmd.comment"),
        "edit.move-line-up" => lmdv_i18n::t!("cmd.moveLineUp"),
        "edit.move-line-down" => lmdv_i18n::t!("cmd.moveLineDown"),
        "edit.duplicate-line" => lmdv_i18n::t!("cmd.copyLineDown"),
        "edit.delete-line" => lmdv_i18n::t!("cmd.deleteLine"),
        "edit.select-line" => lmdv_i18n::t!("cmd.selectLine"),
        "edit.title-case" => lmdv_i18n::t!("cmd.textTitleCase"),
        "edit.uppercase" => lmdv_i18n::t!("cmd.textUppercase"),
        "edit.lowercase" => lmdv_i18n::t!("cmd.textLowercase"),
        "edit.sort-lines" => lmdv_i18n::t!("cmd.textSortLines"),
        "edit.dedupe-lines" => lmdv_i18n::t!("cmd.textDedupeLines"),
        "edit.toggle-task" => lmdv_i18n::t!("cmd.textToggleTask"),
        "edit.renumber-list" => lmdv_i18n::t!("cmd.textRenumberList"),
        "edit.extract-selection" => lmdv_i18n::t!("cmd.extractSelection"),
        "view.toggle-preview" => lmdv_i18n::t!("toolbar.preview"),
        "view.present" => lmdv_i18n::t!("cmd.present"),
        "view.focus-mode" => lmdv_i18n::t!("cmd.focusMode"),
        "view.toggle-browser" => lmdv_i18n::t!("toolbar.tree"),
        "view.toggle-outline" => lmdv_i18n::t!("toolbar.toc"),
        "view.browser-wider" => lmdv_i18n::t!("cmd.pane.browserWider"),
        "view.browser-narrower" => lmdv_i18n::t!("cmd.pane.browserNarrower"),
        "view.browser-width-default" => lmdv_i18n::t!("cmd.pane.browserDefault"),
        "view.browser-width-max" => lmdv_i18n::t!("cmd.pane.browserMax"),
        "view.outline-wider" => lmdv_i18n::t!("cmd.pane.outlineWider"),
        "view.outline-narrower" => lmdv_i18n::t!("cmd.pane.outlineNarrower"),
        "view.outline-width-default" => lmdv_i18n::t!("cmd.pane.outlineDefault"),
        "view.outline-width-max" => lmdv_i18n::t!("cmd.pane.outlineMax"),
        "view.pin" => lmdv_i18n::t!("keys.pin"),
        "browser.up" => lmdv_i18n::t!("pane.up"),
        "browser.search" => lmdv_i18n::t!("pane.searchPlaceholder"),
        "help.keys" => lmdv_i18n::t!("cmd.keys"),
        "app.help" => lmdv_i18n::t!("toolbar.help"),
        "app.settings" => lmdv_i18n::t!("cmd.settings"),
        "app.reader-larger" => lmdv_i18n::t!("rs.larger"),
        "app.reader-smaller" => lmdv_i18n::t!("rs.smaller"),
        "app.reader-size-reset" => lmdv_i18n::t!("pal.resetSize"),
        "app.theme-cycle" => lmdv_i18n::t!("cmd.cycleTheme"),
        "app.reading-settings" => lmdv_i18n::t!("toolbar.reading"),
        "share.menu" => lmdv_i18n::t!("toolbar.share"),
        "share.copy-rich" => lmdv_i18n::t!("share.copy"),
        "share.print" => lmdv_i18n::t!("share.print"),
        "share.pdf" => lmdv_i18n::t!("share.pdf"),
        "share.toggle-break-h1" => lmdv_i18n::t!("share.breakH1"),
        "share.export-html" => lmdv_i18n::t!("share.html"),
        "share.export-docx" => lmdv_i18n::t!("share.docx"),
        "table.copy" => lmdv_i18n::t!("render.copyTable"),
        "table.preview" => lmdv_i18n::t!("zoom.open"),
        "table.edit" => lmdv_i18n::t!("cmd.tableEdit"),
        "table.filter-reset" => lmdv_i18n::t!("cmd.clearTableFilter"),
        "table.sort-reset" => lmdv_i18n::t!("cmd.restoreTableOrder"),
        "file.new-from-template" => lmdv_i18n::t!("cmd.newFromTemplate"),
        "view.task-inbox" => lmdv_i18n::t!("cmd.taskInbox"),
        "view.copy-anchor-link" => lmdv_i18n::t!("ctx.copySectionLink"),
        "view.queue-add" => lmdv_i18n::t!("cmd.queueAdd"),
        "view.queue-remove" => lmdv_i18n::t!("cmd.queueRemove"),
        "view.queue-next" => lmdv_i18n::t!("cmd.queueNext"),
        "bookmark.add" => lmdv_i18n::t!("cmd.bookmarkAdd"),
        "bookmark.jump" => lmdv_i18n::t!("cmd.bookmarkJump"),
        "bookmark.delete" => lmdv_i18n::t!("cmd.bookmarkDelete"),
        "bookmark.list" => lmdv_i18n::t!("cmd.bookmarkList"),
        "view.backlinks" => lmdv_i18n::t!("cmd.backlinks"),
        "view.content-search" => lmdv_i18n::t!("cmd.contentSearch"),
        "workspace.save" => lmdv_i18n::t!("cmd.workspaceSave"),
        "workspace.restore" => lmdv_i18n::t!("cmd.workspaceRestore"),
        "workspace.delete" => lmdv_i18n::t!("cmd.workspaceDelete"),
        "table.tools" => lmdv_i18n::t!("cmd.tableTools"),
        "view.compare" => lmdv_i18n::t!("cmd.compareTabs"),
        "view.annotate" => lmdv_i18n::t!("cmd.annotate"),
        "view.export-annotations" => lmdv_i18n::t!("cmd.exportAnnotations"),
        "view.diagnostics" => lmdv_i18n::t!("cmd.diagnostics"),
        "view.snapshot-history" => lmdv_i18n::t!("cmd.snapshotHistory"),
        _ => return command.title.to_owned(),
    };
    open_string(command, message)
}

/// A command's title from a catalog message, with its shortcut in parentheses
/// cut; the English title when the message is empty.
fn open_string(command: &CommandSpec, message: &str) -> String {
    let label = strip_trailing_keys(message);
    if label.is_empty() { command.title.to_owned() } else { label.to_owned() }
}

/// `text` without a trailing parenthesized shortcut: “Save (Ctrl+S)” → “Save”.
pub(crate) fn strip_trailing_keys(text: &str) -> &str {
    let trimmed = text.trim_end();
    let Some(open) = trimmed.rfind(" (") else { return trimmed };
    if !trimmed.ends_with(')') {
        return trimmed;
    }
    let inside = &trimmed[open + 2..trimmed.len() - 1];
    let shortcut = inside.contains('+') || inside.starts_with('F') || matches!(inside, "Esc" | "Del" | "Ins" | "Tab");
    if shortcut { &trimmed[..open] } else { trimmed }
}

/// One chord's localized key caps (H-05): `Ctrl+Shift+PgDn` →
/// `["Strg", "Umschalt", "Bild↓"]` in German.
///
/// The six `key.*` catalog entries name the keys the original translated
/// (Ctrl, Shift, Space, Esc, PgUp, PgDn); every other name is its own cap, as
/// in the original's `formatKeys`. [`Keybind`](rune_kit::Keybind) draws them.
pub fn keycaps(chord: &str) -> Vec<String> {
    keycaps_in(lmdv_i18n::locale(), chord)
}

/// [`keycaps`] in an explicit locale, so a test reads another language's caps
/// without switching the process-wide one.
pub fn keycaps_in(locale: usize, chord: &str) -> Vec<String> {
    chord
        .split('+')
        .filter(|cap| !cap.is_empty())
        .map(|cap| {
            let key = match cap {
                "Ctrl" | "Control" => lmdv_i18n::key("key.ctrl"),
                "Shift" => lmdv_i18n::key("key.shift"),
                "Space" => lmdv_i18n::key("key.space"),
                "Esc" => lmdv_i18n::key("key.esc"),
                "PgUp" => lmdv_i18n::key("key.pgUp"),
                "PgDn" => lmdv_i18n::key("key.pgDn"),
                _ => return cap.to_owned(),
            };
            lmdv_i18n::text_in(locale, key).to_owned()
        })
        .collect()
}

/// A chord as one text run with the locale's key names: `Ctrl+Shift+S` is
/// `Strg+Umschalt+S` in German. The palette's command rows draw their default
/// key this way; the compact `?` overlay draws the same caps as keycaps.
pub fn chord_text(chord: &str) -> String {
    chord_text_in(lmdv_i18n::locale(), chord)
}

/// [`chord_text`] in an explicit locale.
pub fn chord_text_in(locale: usize, chord: &str) -> String {
    keycaps_in(locale, chord).join("+")
}

/// Looks a command up by its default shortcut, ignoring user overrides.
///
/// Used by tests and the default-behavior contract; the live key handler uses
/// [`command_for_key_with`], and the Help/palette captions use
/// [`effective_chord`] so they name what the user actually pressed (OI-231).
pub fn command_for_key(event: &KeyEvent) -> Option<&'static CommandSpec> {
    command_for_key_with(event, &ShortcutOverrides::new())
}

/// The chords a command answers to after the user's overrides (OI-225).
///
/// An override *replaces* the command's default set: one customized chord is
/// the whole binding, and an empty override unbinds the command. Commands with
/// no override are exactly the shipped defaults, so nothing changes until the
/// user customizes one.
pub fn effective_keys(command: &CommandSpec, overrides: &ShortcutOverrides) -> Vec<String> {
    match overrides.get(command.id) {
        Some(chord) if chord.is_empty() => Vec::new(),
        Some(chord) => vec![chord.clone()],
        None => command.default_keys.iter().map(|chord| (*chord).to_owned()).collect(),
    }
}

fn normalize_chord(chord: &str) -> String {
    chord
        .chars()
        .filter(|character| !character.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .replace("control", "ctrl")
}

/// Finds the command whose shipped chord list contains `chord` (OI-231).
///
/// This maps a caption back to its command so Help can redraw a key table from
/// the user's binding. A chord with no command (a reader key such as `j`, or a
/// mouse gesture) has no override and keeps its shipped caption.
pub fn command_for_default_chord(chord: &str) -> Option<&'static CommandSpec> {
    let wanted = normalize_chord(chord);
    COMMANDS.iter().find(|command| command.default_keys.iter().any(|key| normalize_chord(key) == wanted))
}

/// The command's effective chord when the user customized it (OI-231).
///
/// Returns `(command id, chord)`. `None` keeps the shipped spelling shown in
/// Help and the palette, so an uncustomized command — or one whose empty
/// override unbinds it — never changes a caption. The shipped default is the
/// fallback, as before.
pub fn effective_chord(chord: &str, overrides: &ShortcutOverrides) -> Option<(&'static str, String)> {
    // A chord can be shared by two context-exclusive commands (`Ctrl+F` is
    // both viewer Find and editor Find). Prefer the one the user customized so
    // a Help row still reflects the override; otherwise keep the first default.
    let wanted = normalize_chord(chord);
    let command = COMMANDS
        .iter()
        .find(|command| {
            overrides.contains_key(command.id) && command.default_keys.iter().any(|key| normalize_chord(key) == wanted)
        })
        .or_else(|| command_for_default_chord(chord))?;
    if !overrides.contains_key(command.id) {
        return None;
    }
    let effective = effective_keys(command, overrides);
    let replacement = effective.first()?.clone();
    (normalize_chord(&replacement) != normalize_chord(chord)).then_some((command.id, replacement))
}

/// [`effective_chord`]'s replacement in the current locale's key names.
pub fn effective_chord_text(chord: &str, overrides: &ShortcutOverrides) -> Option<String> {
    effective_chord(chord, overrides).map(|(_, effective)| chord_text(&effective))
}

/// Looks up a command using the user's overrides, ignoring enabled predicates.
///
/// Custom chords win; only commands without an override still listen for their
/// shipped defaults. A chord stolen from a customized command therefore does
/// not fire twice.
pub fn command_for_key_with(event: &KeyEvent, overrides: &ShortcutOverrides) -> Option<&'static CommandSpec> {
    if let Some((id, _)) = overrides.iter().find(|(_, chord)| !chord.is_empty() && key_matches(event, chord))
        && let Some(command) = lookup_command(id)
    {
        return Some(command);
    }
    COMMANDS.iter().find(|command| {
        !overrides.contains_key(command.id) && command.default_keys.iter().any(|chord| key_matches(event, chord))
    })
}

/// Looks up the first *enabled* command matching `event` in `state`.
///
/// `Ctrl+F` belongs to `edit.find` while editing and to `find.open` while
/// reading; both carry the chord and their enabled predicates are disjoint, so
/// the context decides which one the key reaches (R-16/E-21). User overrides
/// are folded in before the enabled test (OI-225).
pub(crate) fn command_for_key_in(state: &WindowState, event: &KeyEvent) -> Option<&'static CommandSpec> {
    let prefs = state.shared().prefs();
    COMMANDS.iter().find(|command| {
        (command.enabled)(state)
            && effective_keys(command, &prefs.key_overrides).iter().any(|chord| key_matches(event, chord))
    })
}

/// Runs a command by id. False when the id is unknown or the command is
/// disabled.
pub fn dispatch_command(state: &mut WindowState, id: &str, tx: &mut Tx) -> bool {
    let Some(command) = lookup_command(id) else { return false };
    if !(command.enabled)(state) {
        return false;
    }
    (command.run)(state, tx);
    state.ui.last_command = Some(id.to_owned());
    true
}

impl WindowState {
    /// Runs a command by id. See [`dispatch_command`].
    pub fn run_command(&mut self, id: &str, tx: &mut Tx) -> bool {
        dispatch_command(self, id, tx)
    }
}

/// Whether a key event matches one of the table's shortcut spellings.
///
/// The grammar covers plain `Ctrl+<letter>` chords, `Ctrl+Shift+<letter>`,
/// `Ctrl+Tab`/`Ctrl+Shift+Tab`, `Ctrl+PgDn`/`Ctrl+PgUp` and their Shift
/// forms, `Ctrl+F1`…`Ctrl+F24`, bare function keys, the `Alt+←`/`Alt+→`
/// navigation chords (the original's Back/Forward) and R-11's bare `?` (the
/// shifted character, with no command modifier). Sequences, localized keys and
/// `Ctrl+1`…`Ctrl+9` (read from the physical digit key, T-09) are not
/// spellings yet.
pub fn key_matches(event: &KeyEvent, chord: &str) -> bool {
    match chord {
        // R-11's keys overlay: `?` arrives as the shifted character itself, so
        // Shift is part of the character, not a modifier to reject.
        "?" => {
            return matches!(&event.key, Key::Text(text) if text == "?")
                && !event.mods.primary()
                && !event.mods.ctrl
                && !event.mods.alt
                && !event.mods.logo;
        }
        // C-11's tab stepping; Tab alone is focus traversal, not a command.
        "Ctrl+Tab" => {
            return event.key == Key::Tab && event.mods.primary() && !event.mods.alt && !event.mods.shift;
        }
        "Ctrl+Shift+Tab" => {
            return event.key == Key::Tab && event.mods.primary() && event.mods.shift && !event.mods.alt;
        }
        // T-08/T-10's Page keys: Page Up and Page Down move along the tabs
        // under Ctrl, and move the front tab itself with Shift (T-10).
        "Ctrl+PgDn" => {
            return event.key == Key::PageDown && event.mods.primary() && !event.mods.alt && !event.mods.shift;
        }
        "Ctrl+PgUp" => {
            return event.key == Key::PageUp && event.mods.primary() && !event.mods.alt && !event.mods.shift;
        }
        "Ctrl+Shift+PgDn" => {
            return event.key == Key::PageDown && event.mods.primary() && event.mods.shift && !event.mods.alt;
        }
        "Ctrl+Shift+PgUp" => {
            return event.key == Key::PageUp && event.mods.primary() && event.mods.shift && !event.mods.alt;
        }
        _ => {}
    }
    if let Some(key) = chord.strip_prefix("Alt+") {
        let key = match key {
            "Left" => Key::Left,
            "Right" => Key::Right,
            _ => return false,
        };
        return event.key == key && event.mods.alt && !event.mods.primary() && !event.mods.shift;
    }
    if let Some(function) = chord.strip_prefix("Ctrl+F").and_then(|number| number.parse::<u8>().ok()) {
        return event.key == Key::Function(function) && event.mods.primary() && !event.mods.alt && !event.mods.shift;
    }
    if let Some(function) = chord.strip_prefix('F').and_then(|number| number.parse::<u8>().ok()) {
        return event.key == Key::Function(function) && !event.mods.primary() && !event.mods.alt;
    }
    if let Some(rest) = chord.strip_prefix("Ctrl+Shift+") {
        let Some(letter) = rest.chars().next() else { return false };
        if rest.len() != letter.len_utf8() {
            return false;
        }
        return event.is_command(letter) && event.mods.shift && !event.mods.alt;
    }
    let Some(letter) = chord.strip_prefix("Ctrl+").and_then(|rest| rest.chars().next()) else {
        return false;
    };
    if chord.len() != "Ctrl+".len() + letter.len_utf8() {
        return false;
    }
    event.is_command(letter) && !event.mods.alt && !event.mods.shift
}

/// Records a key press as the canonical chord spelling the table understands.
///
/// This is the inverse of the grammar in [`key_matches`]. A chord the table
/// cannot spell (a bare letter, an unhandled special key, a modified `?`) is
/// refused rather than stored, so a recorded override always matches the very
/// key that produced it.
pub fn key_event_to_chord(event: &KeyEvent) -> Option<String> {
    let mods = &event.mods;
    let primary = mods.primary();
    if let Key::Text(text) = &event.key
        && text == "?"
        && !primary
        && !mods.ctrl
        && !mods.alt
        && !mods.logo
    {
        return Some("?".to_owned());
    }
    match &event.key {
        Key::Tab if primary && !mods.alt => {
            return Some(if mods.shift { "Ctrl+Shift+Tab" } else { "Ctrl+Tab" }.to_owned());
        }
        Key::PageDown if primary && !mods.alt => {
            return Some(if mods.shift { "Ctrl+Shift+PgDn" } else { "Ctrl+PgDn" }.to_owned());
        }
        Key::PageUp if primary && !mods.alt => {
            return Some(if mods.shift { "Ctrl+Shift+PgUp" } else { "Ctrl+PgUp" }.to_owned());
        }
        Key::Left if mods.alt && !primary && !mods.shift => return Some("Alt+Left".to_owned()),
        Key::Right if mods.alt && !primary && !mods.shift => return Some("Alt+Right".to_owned()),
        Key::Function(number) if !mods.alt => {
            if primary && !mods.shift {
                return Some(format!("Ctrl+F{number}"));
            }
            if !primary {
                return Some(format!("F{number}"));
            }
        }
        Key::Command(letter) if primary && !mods.alt => {
            let letter = letter.to_ascii_uppercase();
            return Some(if mods.shift { format!("Ctrl+Shift+{letter}") } else { format!("Ctrl+{letter}") });
        }
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use rune::{Key, KeyEvent, Mods, Tx};
    use tempfile::TempDir;

    use super::*;
    use crate::test_support;
    use crate::window::WindowState;

    fn window(temp: &TempDir) -> WindowState {
        WindowState::new(test_support::shared(temp))
    }

    fn key(letter: char) -> KeyEvent {
        KeyEvent { key: Key::Command(letter), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } }
    }

    #[test]
    fn every_command_has_a_unique_id_and_title() {
        for (index, command) in COMMANDS.iter().enumerate() {
            assert!(lookup_command(command.id).is_some(), "{} is not in the table", command.id);
            for other in &COMMANDS[index + 1..] {
                assert_ne!(command.id, other.id, "duplicate command id");
                assert_ne!(command.title, other.title, "duplicate command title");
            }
        }
        assert!(lookup_command("file.nope").is_none());
    }

    #[test]
    fn oi227_and_oi228_commands_are_registered() {
        for id in ["browser.git-status", "git.diff-head", "share.export-epub"] {
            let command = lookup_command(id).unwrap_or_else(|| panic!("{id} is missing"));
            assert!(!command.title.is_empty());
            assert!(command.keywords.iter().any(|word| word.contains("git") || word.contains("epub")));
        }
    }

    #[test]
    fn presentation_and_focus_commands_are_dispatchable() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let present = lookup_command("view.present").expect("view.present");
        let focus = lookup_command("view.focus-mode").expect("view.focus-mode");
        assert_eq!(command_title(&state, present), "Present slides");
        assert_eq!(command_title(&state, focus), "Typewriter / focus mode");
        assert!(!(focus.checked.expect("a toggle"))(&state));
        let mut tx = Tx::default();
        assert!(dispatch_command(&mut state, "view.focus-mode", &mut tx));
        assert!(state.focus_enabled());
        assert!((focus.checked.expect("a toggle"))(&state));
        assert_eq!(state.ui.last_command.as_deref(), Some("view.focus-mode"));
    }

    #[test]
    fn oi223_224_commands_are_registered_with_localized_titles() {
        let temp = TempDir::new().unwrap();
        let state = window(&temp);
        let diagnostics = lookup_command("view.diagnostics").expect("the diagnostics command");
        assert_eq!(diagnostics.category, CommandCategory::View);
        assert_eq!(command_title(&state, diagnostics), lmdv_i18n::t!("cmd.diagnostics"));
        let history = lookup_command("view.snapshot-history").expect("the version-history command");
        assert_eq!(history.category, CommandCategory::File);
        assert_eq!(command_title(&state, history), lmdv_i18n::t!("cmd.snapshotHistory"));
        assert!(diagnostics.keywords.contains(&"diagnostics"));
        assert!(history.keywords.contains(&"restore"));
    }

    #[test]
    fn shortcut_strings_do_not_collide() {
        for (index, command) in COMMANDS.iter().enumerate() {
            for chord in command.default_keys {
                for other in &COMMANDS[index + 1..] {
                    for other_chord in other.default_keys {
                        if chord == other_chord {
                            // One chord, two explicitly context-exclusive
                            // commands: Ctrl+F is the editor's panel while
                            // editing and the reading bar while reading
                            // (R-16/E-21).
                            let exclusive = matches!(
                                (command.id, other.id),
                                ("edit.find", "find.open") | ("find.open", "edit.find")
                            );
                            assert!(exclusive, "{} and {} share {chord}", command.id, other.id);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn ctrl_o_and_f1_resolve_to_their_commands() {
        assert_eq!(command_for_key(&key('o')).map(|command| command.id), Some("file.open"));
        assert_eq!(command_for_key(&key('t')).map(|command| command.id), Some("file.new-tab"));
        assert_eq!(command_for_key(&key('w')).map(|command| command.id), Some("file.close-tab"));
        assert_eq!(command_for_key(&key('b')).map(|command| command.id), Some("view.toggle-browser"));
        assert_eq!(command_for_key(&key('i')).map(|command| command.id), Some("view.toggle-outline"));
        assert_eq!(command_for_key(&key('q')).map(|command| command.id), Some("file.quit"));

        let f1 = KeyEvent { key: Key::Function(1), mods: Mods::default() };
        assert_eq!(command_for_key(&f1).map(|command| command.id), Some("app.help"), "F1 opens Help (C-11)");

        let f4 = KeyEvent { key: Key::Function(4), mods: Mods { ctrl: true, cmd: true, ..Mods::default() } };
        assert_eq!(command_for_key(&f4).map(|command| command.id), Some("file.close-tab"));
        assert!(command_for_key(&KeyEvent { key: Key::Function(9), mods: Mods::default() }).is_none());
        assert!(!key_matches(&key('w'), "Ctrl+Shift+W"), "a shift chord is not the plain one");
    }

    #[test]
    fn the_page_keys_carry_the_tab_commands() {
        let ctrl_pgdn = KeyEvent { key: Key::PageDown, mods: Mods { cmd: true, ctrl: true, ..Mods::default() } };
        let ctrl_pgup = KeyEvent { key: Key::PageUp, mods: Mods { cmd: true, ctrl: true, ..Mods::default() } };
        let shift_pgdn =
            KeyEvent { key: Key::PageDown, mods: Mods { cmd: true, ctrl: true, shift: true, ..Mods::default() } };
        let shift_pgup =
            KeyEvent { key: Key::PageUp, mods: Mods { cmd: true, ctrl: true, shift: true, ..Mods::default() } };

        // T-08: Ctrl+Page Down/Up step like Ctrl+Tab (and T-10's Shift forms
        // are their own chords, not the stepping ones).
        assert_eq!(command_for_key(&ctrl_pgdn).map(|command| command.id), Some("tab.next"));
        assert_eq!(command_for_key(&ctrl_pgup).map(|command| command.id), Some("tab.previous"));
        assert!(key_matches(&shift_pgdn, "Ctrl+Shift+PgDn"));
        assert!(key_matches(&shift_pgup, "Ctrl+Shift+PgUp"));
        assert!(!key_matches(&shift_pgdn, "Ctrl+PgDn"), "Shift moves the tab, it does not step");
        assert!(!key_matches(&ctrl_pgdn, "Ctrl+PgUp"));
        assert!(!key_matches(&KeyEvent { key: Key::PageDown, mods: Mods::default() }, "Ctrl+PgDn"));

        // The Help list writes both chords beside their command.
        let next = lookup_command("tab.next").expect("tab.next");
        assert_eq!(next.default_keys, &["Ctrl+Tab", "Ctrl+PgDn"]);
        let previous = lookup_command("tab.previous").expect("tab.previous");
        assert_eq!(previous.default_keys, &["Ctrl+Shift+Tab", "Ctrl+PgUp"]);
    }

    #[test]
    fn question_mark_opens_and_closes_the_keys_overlay() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let question = KeyEvent { key: Key::Text("?".into()), mods: Mods { shift: true, ..Mods::default() } };
        assert!(key_matches(&question, "?"), "R-11: the shifted character is the chord");
        assert_eq!(command_for_key_in(&state, &question).map(|command| command.id), Some("help.keys"));

        // Ctrl/Alt chords and a plain `/` are not the overlay.
        let ctrl = KeyEvent { key: Key::Text("?".into()), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } };
        assert!(!key_matches(&ctrl, "?"));
        assert!(!key_matches(&KeyEvent { key: Key::Text("/".into()), mods: Mods::default() }, "?"));

        let mut tx = Tx::default();
        assert!(state.run_command("help.keys", &mut tx));
        assert_eq!(state.help_view(), Some(crate::window::HelpView::Shortcuts), "the keys dialog opens");
        state.close_help();
        assert!(!state.run_command("edit.from-here", &mut tx), "the reading anchor needs a document");
    }

    #[test]
    fn edit_from_here_opens_the_source_at_the_reading_block() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Reading", "# One\n\nfirst paragraph\n\n## Two\n\nsecond\n");
        let doc = state.active_reader().expect("a model");
        let block = 2;
        let line = doc.block_spans.get(block).expect("a block span").line;
        let key = doc.block_key(block).expect("a key").to_owned();
        state.reading.reader_block.set(Some(block));

        let mut tx = Tx::default();
        let event = KeyEvent { key: Key::Function(2), mods: Mods::default() };
        assert_eq!(command_for_key_in(&state, &event).map(|command| command.id), Some("edit.from-here"));
        assert!(state.run_command("edit.from-here", &mut tx));
        assert_eq!(state.active_tab().expect("a tab").view.mode, crate::window::Mode::Editor);
        let editor = state.active_tab().and_then(|tab| tab.view.editor.as_ref()).expect("the editor");
        let expected = crate::preview_nav::line_start(editor.text(), line);
        assert_eq!(editor.selection(), expected..expected, "the caret is at the block's first line in {key}");
    }

    #[test]
    fn new_tab_appends_and_activates_a_start_page() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();

        assert!(state.run_command("file.new-tab", &mut tx));
        assert_eq!(state.tabs().len(), 2);
        assert_eq!(state.active_index(), 1);
        assert!(state.active_tab().is_some_and(crate::window::Tab::is_start));
        assert_eq!(state.ui.last_command.as_deref(), Some("file.new-tab"));
    }

    #[test]
    fn close_tab_handles_a_document_and_a_lone_start_page() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();
        let tab = state.open_synthetic("One", "text");

        assert!(state.run_command("file.close-tab", &mut tx));
        assert_eq!(state.tabs().len(), 1, "the last document left a start page");
        assert!(state.tabs()[0].is_start());

        assert!(state.run_command("file.close-tab", &mut tx), "closing the lone start page is a window close");
        assert!(state.ui.close_requested);
        assert_eq!(state.tabs().len(), 1);
        assert_ne!(state.tabs()[0].id, tab, "the start page is a fresh tab after the document closed");
    }

    #[test]
    fn view_toggles_report_their_checked_state() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();
        let browser = lookup_command("view.toggle-browser").expect("browser command");
        let outline = lookup_command("view.toggle-outline").expect("outline command");

        assert!(!state.left.is_open());
        assert!(!(browser.checked.expect("checked"))(&state));
        assert!(state.run_command("view.toggle-browser", &mut tx));
        assert!(state.left.is_open());
        assert!((browser.checked.expect("checked"))(&state));
        assert!(state.run_command("view.toggle-outline", &mut tx));
        assert!(state.right.is_open());
        assert!((outline.checked.expect("checked"))(&state));
    }

    #[test]
    fn help_and_quit_change_state() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();

        assert!(state.run_command("help.keys", &mut tx));
        assert_eq!(state.help_view(), Some(crate::window::HelpView::Shortcuts));
        assert!(state.run_command("file.quit", &mut tx));
        assert!(state.ui.quit_requested);
        assert!(state.shared().is_quitting());
    }

    #[test]
    fn new_window_uses_the_opener_seam_and_never_calls_rune() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();
        let chord =
            KeyEvent { key: Key::Command('n'), mods: Mods { cmd: true, ctrl: true, shift: true, ..Mods::default() } };
        assert_eq!(command_for_key(&chord).map(|command| command.id), Some("file.new-window"));

        // Without an opener the command still succeeds and reports why.
        assert!(state.run_command("file.new-window", &mut tx));
        assert!(state.ui.notice.as_ref().is_some_and(|notice| notice.text.contains("new window")));
        assert_eq!(state.shared().windows().len(), 1, "a unit test never opened a native window");
    }

    #[test]
    fn close_window_goes_through_the_dirty_guard() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();
        let tab = state.open_synthetic("Dirty", "text");
        let doc = state.tab(tab).and_then(crate::window::Tab::document).cloned().expect("doc");
        doc.apply(0..4, "changed");
        state.sync_tab_dirty(&doc);

        let chord =
            KeyEvent { key: Key::Command('w'), mods: Mods { cmd: true, ctrl: true, shift: true, ..Mods::default() } };
        assert_eq!(command_for_key(&chord).map(|command| command.id), Some("file.close-window"));
        assert!(state.run_command("file.close-window", &mut tx));
        assert!(matches!(state.prompt(), Some(crate::editor::Prompt::CloseWindow)));
        assert!(!state.ui.close_requested, "the close waits for the dialog");
    }

    #[test]
    fn ctrl_f_is_context_exclusive_between_viewer_and_editor() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Find", "# Note\n\nBody\n");
        let chord = KeyEvent { key: Key::Command('f'), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } };
        assert_eq!(
            command_for_key_in(&state, &chord).map(|command| command.id),
            Some("find.open"),
            "viewer Ctrl+F opens the reading bar"
        );
        assert!(!(lookup_command("edit.find").expect("edit.find").enabled)(&state));

        let mut tx = Tx::default();
        assert!(state.enter_editor(None, &mut tx));
        assert_eq!(
            command_for_key_in(&state, &chord).map(|command| command.id),
            Some("edit.find"),
            "editor Ctrl+F keeps the editor panel"
        );
        assert!(!(lookup_command("find.open").expect("find.open").enabled)(&state));
    }

    #[test]
    fn dispatch_rejects_unknown_ids() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();
        assert!(!state.run_command("file.nope", &mut tx));
        assert!(state.ui.last_command.is_none());
    }

    #[test]
    fn open_is_the_only_command_that_asks_the_host_for_a_dialog() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();
        assert!(state.run_command("file.open", &mut tx));
        assert_eq!(state.tabs().len(), 1, "the dialog itself does not change tabs");
        assert_eq!(state.ui.last_command.as_deref(), Some("file.open"));
        let requests = format!("{tx:?}");
        assert_eq!(requests.matches("FileDialogCall").count(), 1, "one dialog was asked for: {requests}");
        assert!(requests.contains("(Open, true,"), "Ctrl+O asks for a multi-select Open dialog: {requests}");
    }

    #[test]
    fn three_picked_files_open_one_front_and_two_background_tabs_in_order() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();
        let paths: Vec<_> = ["first.md", "second.md", "third.md"].iter().map(|name| temp.path().join(name)).collect();
        let handles = paths.iter().cloned().map(rune::FileHandle::from_path).collect();
        open_selected_files(&mut state, handles, &mut tx);

        assert_eq!(state.tabs().len(), paths.len(), "the front start page is replaced by the first file");
        assert_eq!(state.active_index(), 0, "the first picked file stays in front");
        for (tab, path) in state.tabs().iter().zip(&paths) {
            let actual = tab.document().and_then(|doc| doc.key.borrow().path().map(|path| path.to_path_buf()));
            assert_eq!(actual.as_deref(), Some(path.as_path()), "tabs follow selection order");
        }
    }

    #[test]
    fn oi225_an_override_replaces_the_default_chord_and_reset_restores_it() {
        let save = lookup_command("file.save").unwrap();
        assert_eq!(effective_keys(save, &ShortcutOverrides::new()), vec!["Ctrl+S"]);
        assert_eq!(command_for_key(&key('s')).map(|command| command.id), Some("file.save"));

        let mut overrides = ShortcutOverrides::new();
        overrides.insert("file.save".into(), "Ctrl+Alt+S".into());
        assert_eq!(effective_keys(save, &overrides), vec!["Ctrl+Alt+S"]);
        assert_eq!(command_for_key_with(&key('s'), &overrides).map(|command| command.id), None);
        // Use a spelling the grammar can express so the recorded chord always
        // matches the key that produced it.
        overrides.insert("file.save".into(), "Ctrl+F6".into());
        let f6 = KeyEvent { key: Key::Function(6), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } };
        assert!(key_matches(&f6, "Ctrl+F6"), "the recorded chord must match its key");
        assert_eq!(command_for_key_with(&f6, &overrides).map(|command| command.id), Some("file.save"));
        assert_eq!(command_for_key_with(&key('s'), &overrides).map(|command| command.id), None);

        // Clearing the override returns the exact default behavior.
        overrides.clear();
        assert_eq!(command_for_key_with(&key('s'), &overrides).map(|command| command.id), Some("file.save"));
    }

    #[test]
    fn oi225_an_empty_override_unbinds_a_command() {
        let mut overrides = ShortcutOverrides::new();
        overrides.insert("file.save".into(), String::new());
        assert!(effective_keys(lookup_command("file.save").unwrap(), &overrides).is_empty());
        assert!(command_for_key_with(&key('s'), &overrides).is_none());
    }

    #[test]
    fn oi225_conflicting_defaults_are_detected_before_assignment() {
        // The conflict rule the settings page applies: a chord already carried
        // by another command must be refused with a visible notice.
        let conflict = |id: &str, chord: &str| {
            let overrides = ShortcutOverrides::new();
            COMMANDS
                .iter()
                .find(|command| command.id != id && effective_keys(command, &overrides).iter().any(|c| c == chord))
                .map(|command| command.id)
        };
        assert_eq!(conflict("file.save", "Ctrl+O"), Some("file.open"));
        assert_eq!(conflict("file.save", "Ctrl+S"), None, "a command never conflicts with itself");
    }

    #[test]
    fn oi225_recorded_key_events_round_trip_through_the_chord_grammar() {
        for (event, chord) in [
            (key('s'), "Ctrl+S"),
            (
                KeyEvent {
                    key: Key::Command('s'),
                    mods: Mods { cmd: true, ctrl: true, shift: true, ..Mods::default() },
                },
                "Ctrl+Shift+S",
            ),
            (KeyEvent { key: Key::Function(1), mods: Mods::default() }, "F1"),
            (KeyEvent { key: Key::Function(5), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } }, "Ctrl+F5"),
            (KeyEvent { key: Key::Tab, mods: Mods { cmd: true, ctrl: true, ..Mods::default() } }, "Ctrl+Tab"),
            (KeyEvent { key: Key::PageDown, mods: Mods { cmd: true, ctrl: true, ..Mods::default() } }, "Ctrl+PgDn"),
            (KeyEvent { key: Key::Left, mods: Mods { alt: true, ..Mods::default() } }, "Alt+Left"),
            (KeyEvent { key: Key::Text("?".into()), mods: Mods::default() }, "?"),
        ] {
            assert_eq!(key_event_to_chord(&event).as_deref(), Some(chord));
            assert!(key_matches(&event, chord), "{chord} must match the key that recorded it");
        }
        assert_eq!(key_event_to_chord(&KeyEvent { key: Key::Command('s'), mods: Mods::default() }), None);
        let mut overrides = ShortcutOverrides::new();
        // `file.new-tab` is always enabled, so the state-aware lookup is tested
        // without needing an open document.
        overrides.insert("file.new-tab".into(), "Ctrl+F6".into());
        let state = window(&TempDir::new().unwrap());
        let f6 = KeyEvent { key: Key::Function(6), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } };
        // The state-aware lookup reads the shared prefs; inject the override
        // through the same funnel the settings action uses.
        assert!(state.shared().set_prefs(lmdv_core::Prefs { key_overrides: overrides, ..lmdv_core::Prefs::default() }));
        assert_eq!(command_for_key_in(&state, &f6).map(|command| command.id), Some("file.new-tab"));
    }

    #[test]
    fn oi231_effective_chord_uses_the_override_and_falls_back_to_the_default() {
        assert_eq!(effective_chord("Ctrl+S", &ShortcutOverrides::new()), None, "a default stays a default");

        let mut overrides = ShortcutOverrides::new();
        overrides.insert("file.save".into(), "Ctrl+Alt+S".into());
        assert_eq!(effective_chord("Ctrl+S", &overrides), Some(("file.save", "Ctrl+Alt+S".to_owned())));
        assert_eq!(effective_chord_text("Ctrl+S", &overrides).as_deref(), Some("Ctrl+Alt+S"));

        // `Ctrl+F` is shared by the viewer and editor Find commands; the
        // customized one wins so its Help row redraws (OI-231).
        overrides.insert("find.open".into(), "Ctrl+Alt+F".into());
        assert_eq!(effective_chord("Ctrl+F", &overrides), Some(("find.open", "Ctrl+Alt+F".to_owned())));

        // An empty override unbinds the command; Help keeps the shipped cap.
        let mut unbound = ShortcutOverrides::new();
        unbound.insert("file.save".into(), String::new());
        assert_eq!(effective_chord("Ctrl+S", &unbound), None);
    }
}

#[cfg(test)]
mod feature_command_tests {
    use super::*;
    use crate::test_support;
    use rune::Tx;
    use tempfile::TempDir;

    fn window(temp: &TempDir) -> WindowState {
        WindowState::new(test_support::shared(temp))
    }

    #[test]
    fn reader_feature_commands_are_registered_localized_and_enabled_in_context() {
        let temp = TempDir::new().unwrap();
        let state = window(&temp);
        for id in [
            "bookmark.add",
            "bookmark.jump",
            "bookmark.delete",
            "bookmark.list",
            "find.regex",
            "find.whole-word",
            "edit.title-case",
            "edit.uppercase",
            "edit.lowercase",
            "edit.sort-lines",
            "edit.dedupe-lines",
            "edit.toggle-task",
            "edit.renumber-list",
            "edit.extract-selection",
        ] {
            let command = lookup_command(id).unwrap_or_else(|| panic!("{id} is missing"));
            assert!(!command.title.is_empty());
        }
        let bookmark_add = lookup_command("bookmark.add").unwrap();
        assert!(!(bookmark_add.enabled)(&state), "no document open");
        let regex = lookup_command("find.regex").unwrap();
        let word = lookup_command("find.whole-word").unwrap();
        assert!(!(regex.enabled)(&state));
        assert!(!(word.enabled)(&state));

        let mut state = state;
        state.open_synthetic("Commands", "# One\n\nBody.\n");
        assert!((bookmark_add.enabled)(&state), "a parsed document can hold bookmarks");
        assert_eq!(command_title(&state, bookmark_add), lmdv_i18n::t!("cmd.bookmarkAdd"));
        assert_eq!(
            command_title(&state, lookup_command("edit.extract-selection").unwrap()),
            lmdv_i18n::t!("cmd.extractSelection")
        );
        for id in [
            "edit.title-case",
            "edit.uppercase",
            "edit.lowercase",
            "edit.sort-lines",
            "edit.dedupe-lines",
            "edit.toggle-task",
            "edit.renumber-list",
            "edit.extract-selection",
        ] {
            assert!(is_editor_command(id), "{id} carries the Editor palette tag");
        }

        let mut tx = Tx::default();
        state.show_reader_find("One");
        let regex = lookup_command("find.regex").unwrap();
        assert!((regex.enabled)(&state));
        assert!(dispatch_command(&mut state, "find.regex", &mut tx));
        assert!(state.active_tab().is_some_and(|tab| tab.view.reader_find.regex));

        state.open_bookmark_dialog(crate::window::BookmarkAction::Add, &mut tx);
        assert!(state.ui.bookmark.is_some());
        state.bookmark_name.replace_text("Here");
        state.submit_bookmark_add();
        assert_eq!(state.active_bookmarks().len(), 1);
    }
}
