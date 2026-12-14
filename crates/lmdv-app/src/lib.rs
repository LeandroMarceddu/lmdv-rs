//! The lmdv application shell.
//!
//! P2 scope: one Rune window over the shared document registry, a tab strip, a
//! start page with recents, a command registry, generation-guarded load jobs,
//! and the real reading surface: `lmdv-md` parses on a worker, `lmdv-render`
//! draws the article from the cached `Arc<MdDoc>`, `lmdv-math` supplies formula
//! images and `rune::ImageCache` the document's pictures. Outline, `--line` and
//! reading positions all address the model's source maps.
//!
//! Architecture rules this crate keeps:
//!
//! * no filesystem I/O in handlers or views — loading, saving, probing parses
//!   and store flushes are `jobs` posted back through a per-window
//!   [`WorkerMailbox`]; picture paths go through `lmdv-io`'s path policy and
//!   `rune::ImageCache` decodes on its own threads;
//! * every disk operation goes through `lmdv-io` in handlers and views;
//!   `export_io` is the one worker-only exception, for reading a policy-checked
//!   asset and writing an export target (never mounted in a frame);
//! * no `unwrap` in UI paths — a document that disappeared after a close race
//!   is a normal `None`;
//! * views stay pure: the reader view reads state and `Cx`, and reports its
//!   scroll offset through a `Cell` for `poll` to observe;
//! * one [`Document`](lmdv_core::Document) per file per process; at most one tab
//!   per document per window.
//!
//! The binary calls [`run`] with the parsed [`lmdv_io::Launch`].

#![forbid(unsafe_code)]

mod actions;
#[cfg(test)]
mod actions_tests;
mod anchor_link;
#[cfg(test)]
mod anchor_link_tests;
mod annotations;
mod app;
mod appearance;
mod asset_manager;
mod backlinks;
#[cfg(test)]
mod backlinks_tests;
mod block_ui;
#[cfg(test)]
mod block_ui_tests;
mod browser;
#[cfg(test)]
mod browser_tests;
mod bulk_replace;
#[cfg(test)]
mod bulk_replace_tests;
mod commands;
mod content_search;
#[cfg(test)]
mod content_search_tests;
mod diagnostics;
mod diff_view;
#[cfg(test)]
mod diff_view_tests;
mod edit_ui;
#[cfg(test)]
mod edit_ui_tests;
mod editor;
#[cfg(test)]
mod editor_tests;
mod export_io;
mod focus_mode;
#[cfg(test)]
mod focus_mode_tests;
mod fuzzy;
mod help;
#[cfg(test)]
mod help_tests;
mod icons;
mod images;
mod indent;
mod jobs;
mod lightbox;
#[cfg(test)]
mod lightbox_tests;
mod links;
mod math;
mod media;
#[cfg(test)]
mod media_tests;
mod minimap;
#[cfg(test)]
mod minimap_tests;
mod nav;
#[cfg(test)]
mod nav_tests;
mod outline;
#[cfg(test)]
mod p2_tests;
mod palette;
#[cfg(test)]
mod palette_tests;
mod palette_ui;
mod peek;
#[cfg(test)]
mod peek_tests;
mod presentation;
#[cfg(test)]
mod presentation_tests;
mod preview_nav;
#[cfg(test)]
mod preview_nav_tests;
mod reader;
mod reader_find;
#[cfg(test)]
mod reader_find_tests;
mod reading;
mod reading_keys;
#[cfg(test)]
mod reading_keys_tests;
mod reading_meta;
mod reading_queue;
#[cfg(test)]
mod reading_queue_tests;
#[cfg(test)]
mod rename_tests;
mod section;
#[cfg(test)]
mod section_tests;
mod session;
mod settings;
#[cfg(test)]
mod settings_tests;
mod settings_ui;
mod share;
#[cfg(test)]
mod share_tests;
mod shared;
mod tab_card;
#[cfg(test)]
mod tab_card_tests;
mod tab_keys;
#[cfg(test)]
mod tab_keys_tests;
mod tab_list;
mod table_grid;
#[cfg(test)]
mod table_grid_tests;
mod table_tools;
#[cfg(test)]
mod table_tools_tests;
mod table_ui;
mod tables;
#[cfg(test)]
mod tables_tests;
mod task_inbox;
#[cfg(test)]
mod task_inbox_tests;
mod theme_editor;
mod theme_io;

pub use backlinks::{Backlink, BacklinkIndex};
pub use task_inbox::{TaskInboxItem, collect};
mod tasks;
#[cfg(test)]
mod tasks_tests;
mod tear_out;
#[cfg(test)]
mod tear_out_tests;
mod templates;
#[cfg(test)]
mod templates_tests;
#[cfg(test)]
mod test_support;
mod transfer;
#[cfg(test)]
mod transfer_tests;
mod view;
mod window;
mod windows;
mod word_boundary;
mod workspaces;
#[cfg(test)]
mod workspaces_tests;

pub use actions::{ClosedTab, MAX_CLOSED_TABS, TabActionsState, pasted_text, pasted_title};
pub use app::{SCENES, Scene, run, run_with_dirs};
pub use appearance::{Appearance, AppearanceKey, apply_kit_edit, palette_with_edit};
pub use browser::{
    BrowserMenu, BrowserMenuAction, BrowserMenuEntry, BrowserRow, BrowserState, SEARCH_DEBOUNCE, SearchRow,
    browser_menu_entries, collapse_key, markdown_link, relative_path, search_prefill,
};
pub use bulk_replace::{
    BULK_SKIP_FOLDERS, BULK_SNIPPET_CHARS, BulkFilePreview, BulkLimits, BulkMatch, BulkPreview, BulkReport,
    BulkRequest, BulkSkipReason, BulkSkippedFile, BulkState, BulkWriteOutcome, BulkWriteTarget, MAX_BULK_DEPTH,
    MAX_BULK_FILE_BYTES, MAX_BULK_FILES, MAX_BULK_MATCHES, MAX_BULK_TOTAL_BYTES, Rewrite, preserve_case, rewrite,
    scan_folder, write_targets,
};
pub use commands::{
    COMMANDS, CommandCategory, CommandSpec, command_for_default_chord, command_for_key, command_for_key_with,
    dispatch_command, effective_chord, effective_chord_text, effective_keys, key_event_to_chord, key_matches,
    lookup_command,
};
pub use diagnostics::{Finding, FindingKind, Inventory, MAX_IMAGE_BYTES, collect as collect_diagnostics};
pub use edit_ui::{FindBar, GotoLine, SlashItem, SlashMenu, TextTransform, WIKI_SUGGEST_MAX, WikiItem, WikiMenu};
pub use images::{ImageCacheState, WindowImages};
pub use jobs::{AssetSource, GenerationTracker, JobHub, JobMsg, TextWriteKind, WorkerMailbox};
pub use lightbox::{Lightbox, LightboxMode, scene_lightbox};
pub use links::{LinkTarget, is_markdown};
pub use math::{MathCache, WindowMath};
pub use nav::{JUMP_INSET, MIN_JUMP_DISTANCE, PASTED_PREFIX};
pub use preview_nav::{BlockMenu, locate_word};
pub use reader::{ReaderView, ScrollSignal, ScrollSnapshot, ViewportAnchor};
pub use reader_find::{ReaderFind, find_in_document, find_in_document_with, reader_find_prefill};
pub use reading::LineFlash;
pub use reading_meta::{ReadingStats, reading_stats};
pub use section::{SectionLineFrame, SectionLineState, SectionSegment, progress_width};
pub use settings::{
    COLUMN_WIDTHS, LARGE_FILE_MODES, LINE_HEIGHTS, READER_FONTS, SIDE_SIZES, SettingsState, THEMES, apply_locale,
    column_max_width, language_options, locale_index, pane_kit, pane_scale, theme_label,
};
pub use settings_ui::{scene_settings, scene_settings_shortcuts, scene_settings_theme};
pub use share::{
    EpubJob, EpubOutcome, EpubSpec, ExportFonts, ExportFormat, ExportOutcome, ShareItem, ShareState, export_base,
    file_safe_name, medium_date, pdf_fonts,
};
pub use shared::{AppShared, ParsedDoc, UiMailbox, UiMsg, unix_millis};
pub use tab_card::{TAB_CARD_DELAY, TAB_CARD_KEY, TabCardContent, TabCardState, card_content};
pub use tab_list::{STRIP_OVERFLOW_SLACK, TAB_LIST_BUTTON_KEY, TAB_LIST_MENU_KEY, TabListState, strip_overflows};
pub use table_grid::{
    GRID_JOURNAL_MAX, GridChange, GridOpenError, GridRange, GridSource, GridStep, TableGrid, parse_grid_source,
    split_row_cells, table_grid_cell_key, table_grid_input_key, table_grid_row_key,
};
pub use table_ui::{scene_table_grid, scene_table_preview, scene_table_tools};
pub use tables::{
    TablePreview, TableState, TableTarget, TableTool, TableToolsState, export_table, fold, highlight_ranges,
    markdown_table, minimum_widths, plain_matrix, plan_widths, tool_matrix,
};
pub use theme_editor::{is_color, is_spacing, snapshot as snapshot_theme, validate as validate_theme};
pub use theme_io::{ThemeIo, ThemeIoResult};
pub use transfer::{IncomingHover, Outgoing, ReturnReason, TabMenu, TransferMsg, TransferToken, WindowTarget};
pub use view::{
    PRESENTATION_KEY, PRESENTATION_SLIDE_KEY, PRESENTATION_SOURCE_KEY, scene_annotations, scene_bookmark_add,
    scene_bookmark_dialog, scene_browser, scene_browser_git, scene_browser_menu, scene_bulk_replace, scene_compare,
    scene_diagnostics, scene_editor, scene_editor_block, scene_editor_size, scene_editor_transforms, scene_editor_wiki,
    scene_focus_mode, scene_help, scene_help_full, scene_presentation, scene_reader, scene_reader_black,
    scene_reader_bookmarks, scene_reader_find, scene_reader_find_regex, scene_reader_line, scene_reader_outline,
    scene_reader_progress, scene_reader_section, scene_reader_sepia, scene_share, scene_snapshot_history,
    scene_snapshot_restore, scene_start, scene_tab_card, scene_tab_menu, scene_tab_menu_file, scene_tab_overflow,
    scene_tab_window_menu, scene_tabs,
};
pub use window::{
    AnnotationTarget, BookmarkAction, BookmarkPanel, CloseOutcome, CompareDoc, CompareState, DiagnosticsPanel,
    DocumentBookmark, FocusState, HelpView, Mode, Notice, PresentationState, SnapshotPanel, SnapshotRestore, Tab,
    TabSource, TabView, UiState, WindowState, parse_tab_key, tab_key, title_for_path,
};
pub use windows::{
    OpenedWindow, RouteAction, RouteDecision, RouteQuery, RouteReason, WakeSet, WindowEntry, WindowHandles, WindowKind,
    WindowOpenRequest, WindowOpener, WindowRegistry, WindowSnapshot, open_runtime_window, window_key,
};
