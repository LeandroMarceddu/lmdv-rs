//! Edit mode: the editor session, live preview, saving, conflicts, drafts, the
//! file watcher's decisions and the close guards (E-01–E-19, E-39, E-40).
//!
//! Everything here is UI state and job orchestration. Reading and writing the
//! disk happen in `crate::jobs`; this module only decides what to ask for and
//! what a completion means. The canonical text stays in the shared
//! [`Document`](lmdv_core::Document); the [`EditorSession`] is the editor's view
//! of it and supplies selection, undo, line ending and draft text.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lmdv_core::{DocStatus, Document, DocumentId, DocumentKey, Draft, EditLease, FileMeta, JobId, TabId, hash_text};
use lmdv_edit::EditorSession;
use lmdv_edit::spell::{Availability, compose_underlines};
use lmdv_io::store::StorePatch;
use lmdv_io::{ReadError, WriteError};
use rune::{FileDialogOptions, Key, KeyEvent, Span, TextEdit, Tx};
use rune_kit::syntax::SyntaxTheme;

use crate::commands::MARKDOWN_EXTENSIONS;
use crate::jobs::{JobMsg, SpellMailbox, SpellMsg, WorkerMailbox};
use crate::reader::ScrollSnapshot;
use crate::shared::{SpellDiscovery, UiMsg};
use crate::window::{Mode, NOTICE_SECONDS, NoticeAction, NoticeKind, Tab, WindowState, title_for_path};
use crate::windows::{CloseDoc, close_title};

pub(crate) mod scroll_sync;

use scroll_sync::{ENTRY_SUPPRESS, EditorTop, PreviewGeometry, PreviewSync, RowLayout, RowProbe, VisualCache};

/// The sanitized `assets/<name>` file name a plan resolved to (OI-216).
/// `store_bytes` sanitizes it again idempotently, so the link the worker
/// returns is exactly the one the planner built.
fn asset_name(plan: &crate::asset_manager::AssetPlan) -> String {
    plan.target.file_name().and_then(|name| name.to_str()).unwrap_or("pasted.png").to_owned()
}

/// How long after the last keystroke the preview parses (E-05).
pub const PREVIEW_DEBOUNCE: f64 = 0.2;
/// How long after the last keystroke the crash draft is written (E-16).
pub const DRAFT_DEBOUNCE: f64 = 1.0;
/// How long after the last keystroke the source is spellchecked (E-SPELL).
pub const SPELL_DEBOUNCE: f64 = 0.30;
/// Before the source view reports its visible rows, this many blocks are
/// checked in block mode (the first screenful, capped).
const SPELL_BLOCK_FALLBACK: usize = 40;
/// How long the saved check stays visible (E-08).
pub const SAVED_FLASH_SECONDS: f64 = 1.4;
/// Watcher events within this window after our own save are ignored.
pub const OWN_WRITE_SUPPRESS: Duration = Duration::from_millis(1500);
/// After Escape leaves the source field, Tab within this window leaves the
/// editor instead of indenting (E-33).
pub const ESCAPE_TAB_WINDOW: Duration = Duration::from_secs(2);
/// Below this shell width only the source is shown (E-02).
pub const NARROW_SPLIT_WIDTH: f32 = 760.0;
/// The source pane's share of the split at the start.
pub const SPLIT_DEFAULT: f32 = 0.5;
/// The divider the drag can move the split inside.
pub const SPLIT_MIN: f32 = 0.2;
pub const SPLIT_MAX: f32 = 0.8;

/// What to do once a save completes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AfterSave {
    /// Just save.
    #[default]
    Dismiss,
    /// Leave edit mode and return to the reading view.
    LeaveEditor,
    /// Close this tab.
    CloseTab(TabId),
    /// Close the window when every dirty document is saved.
    CloseWindow,
    /// Save every dirty document in every window, then quit (aggregate quit).
    Quit,
}

/// A decision the user must make. Dialogs are rendered from this value.
#[derive(Clone, Debug, PartialEq)]
pub enum Prompt {
    /// `Ctrl+E` with unsaved edits (E-13).
    DiscardEdit { doc: DocumentId },
    /// Closing a dirty tab (E-08/T-05).
    CloseTab { tab: TabId, doc: DocumentId },
    /// Closing the window with dirty documents.
    CloseWindow,
    /// The file changed on disk while the buffer is dirty (E-10).
    SaveConflict { doc: DocumentId, after: AfterSave },
    /// A viewer task tick's file changed on disk before its save landed.
    TaskConflict { edit: crate::tasks::TaskEdit },
    /// The file was deleted while open (E-10).
    FileDeleted { doc: DocumentId, after: AfterSave },
    /// The watcher saw a change on disk for a dirty buffer.
    DiskChanged { doc: DocumentId },
    /// A crash draft differs from the file (E-17).
    Draft { doc: DocumentId, key: String, draft: Draft },
    /// Another window holds the edit lease (E-01, T-SHARED).
    LeaseHeld { holder: EditLease },
    /// Quit with unsaved documents in one or more windows (P4-02a).
    Quit,
    /// OI-051: a local link resolved to a non-Markdown file the desktop may
    /// open. The primary action hands `path` to `AppShared::open_external` on a
    /// worker; Cancel falls back to L-07's plain notice (`msg.notMarkdown`).
    /// Scripts and programs never reach this prompt — they keep a reveal-only
    /// notice, so untrusted Markdown cannot run one.
    OpenExternal { path: PathBuf },
    /// ADR-029: one daily release notice. The link opens only when the user
    /// presses the primary button; nothing is downloaded, installed or started.
    UpdateAvailable { version: String, url: String },
}

impl Prompt {
    /// The dialog's title.
    pub fn title(&self) -> &'static str {
        match self {
            Self::DiscardEdit { .. } => lmdv_i18n::t!("msg.discardTitle"),
            Self::CloseTab { .. } => lmdv_i18n::t!("prompt.closeTabTitle"),
            Self::CloseWindow => lmdv_i18n::t!("prompt.closeWindowTitle"),
            Self::SaveConflict { .. } => lmdv_i18n::t!("msg.conflictTitle"),
            Self::TaskConflict { .. } => lmdv_i18n::t!("msg.conflictTitle"),
            Self::FileDeleted { .. } => lmdv_i18n::t!("prompt.deletedTitle"),
            Self::DiskChanged { .. } => lmdv_i18n::t!("msg.conflictTitle"),
            Self::Draft { .. } => lmdv_i18n::t!("prompt.draftTitle"),
            Self::LeaseHeld { .. } => lmdv_i18n::t!("prompt.leaseTitle"),
            Self::Quit => lmdv_i18n::t!("prompt.quitTitle"),
            Self::OpenExternal { .. } => lmdv_i18n::t!("render.openExternally"),
            Self::UpdateAvailable { .. } => lmdv_i18n::t!("prompt.updateTitle"),
        }
    }
}

/// The aggregate quit's documents and the one-at-a-time save cursor.
///
/// The initiating window names every document in one dialog, then saves them
/// in turn. Each id appears once, so a document shown in two windows is saved
/// once. A failed or abandoned save clears the guard and keeps the app open.
#[derive(Debug, Default)]
pub struct QuitGuard {
    /// Every document the question is about, deduplicated by id.
    pub docs: Vec<DocumentId>,
    /// The dialog names, in the same order as `docs`.
    pub names: Vec<String>,
    /// Documents still waiting for their save.
    pub queue: VecDeque<DocumentId>,
    /// Saves are running; the quit follows when the queue empties.
    pub saving: bool,
}

impl QuitGuard {
    /// Forgets the plan and stops treating the next save as part of a quit.
    fn clear(&mut self) {
        self.docs.clear();
        self.names.clear();
        self.queue.clear();
        self.saving = false;
    }
}

/// A Save as whose chosen path is being checked before anything is written.
///
/// The probe answers with the file's metadata, so E-12's duplicate is found by
/// identity — a symlink, a hard link or a different spelling of the same file
/// is the same document.
#[derive(Clone, Debug)]
pub struct PendingSaveAs {
    /// The path the dialog returned.
    pub path: PathBuf,
    /// What to do once the write lands.
    pub after: AfterSave,
}

/// Save as' path probes, one at a time per document.
///
/// The answer is a metadata job on a worker: a handler never stats a file.
/// It answers into this own mailbox because the window's job dispatcher drops
/// [`JobMsg::Probed`] today — that route is reserved for the watcher's reload.
#[derive(Default)]
pub struct SaveAsState {
    /// Chosen paths waiting for their probe, by document.
    pub pending: HashMap<DocumentId, PendingSaveAs>,
    /// One probe generation per document; a newer Save as supersedes an older.
    pub probes: crate::jobs::GenerationTracker,
    /// Where [`crate::jobs::JobHub::probe`] answers, built on first use.
    mailbox: Option<Arc<WorkerMailbox>>,
}

/// The last spelling result for one tab, in whole-source byte coordinates.
#[derive(Clone, Debug)]
pub struct SpellCheck {
    /// The editor revision the ranges belong to; an edit invalidates them.
    pub revision: u64,
    /// The source range that was checked.
    pub window: Range<usize>,
    /// The whole buffer was checked (the single field), so every range applies.
    pub whole: bool,
    /// The misspelled words, in text order.
    pub ranges: Vec<Range<usize>>,
}

/// Per-window spellcheck state: the worker mailbox, the debounce timer and the
/// last answer per tab. The dictionary itself lives in [`crate::shared`] once.
#[derive(Default)]
pub struct SpellState {
    mailbox: Option<Arc<SpellMailbox>>,
    checks: HashMap<TabId, SpellCheck>,
    /// The debounce due time.
    due: Option<f64>,
    /// The check on the worker, so its answer can be matched.
    in_flight: Option<lmdv_core::JobId>,
    in_flight_tab: Option<TabId>,
    /// The (tab, revision) the debounce was last armed for.
    seen: Option<(TabId, u64)>,
    /// The shared dictionary generation the cache belongs to.
    generation: u64,
}

impl SpellState {
    pub(crate) fn check_for(&self, tab: TabId) -> Option<&SpellCheck> {
        self.checks.get(&tab)
    }

    /// Forgets the ranges, the timer and any in-flight answer, for a new or
    /// left editor session or a refreshed dictionary.
    pub(crate) fn reset(&mut self) {
        self.checks.clear();
        self.due = None;
        self.seen = None;
        self.in_flight = None;
        self.in_flight_tab = None;
    }

    /// Whether a check is running for `tab`.
    #[cfg(test)]
    pub(crate) fn is_checking(&self, tab: TabId) -> bool {
        self.in_flight.is_some() && self.in_flight_tab == Some(tab)
    }

    /// The ranges the last check left for `tab`, for tests.
    #[cfg(test)]
    pub(crate) fn ranges(&self, tab: TabId) -> Option<&[Range<usize>]> {
        self.check_for(tab).map(|check| check.ranges.as_slice())
    }
}

/// What a reload does with the text the worker reads back (R-21/R-22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReloadIntent {
    /// Replace the buffer and reparse (an explicit reload, a conflict reload).
    Replace,
    /// Compare first: an unchanged read only updates the saved baseline, so
    /// an mtime-only `touch` changes nothing on screen.
    Compare,
    /// E-15's same-file reopen: an unchanged read updates the baseline, a
    /// different read reloads a clean view with its anchor restored and is only
    /// announced for a dirty buffer, which is never read over.
    ReopenCheck,
}

/// Editor-side window state. `scratch` keeps the `on_edit` accessor total when
/// no tab is in edit mode.
/// How many rendered diagrams one window keeps (E-06).
pub const MERMAID_CACHE_ENTRIES: usize = 24;

/// Rendered Mermaid cards, keyed by source and cleared when the theme changes
/// (E-06).
///
/// The cards live in Rune elements, so they are described here as cheap clones
/// of the same tree the renderer built. `VecDeque` gives a bounded LRU: a hit
/// moves the card to the back, a miss pushes it there and the front falls off
/// past [`MERMAID_CACHE_ENTRIES`].
#[derive(Default)]
pub struct MermaidCache {
    inner: RefCell<MermaidEntries>,
    hits: Cell<usize>,
    writes: Cell<usize>,
}

#[derive(Default)]
struct MermaidEntries {
    theme: Option<u64>,
    entries: VecDeque<(String, rune::El)>,
}

impl MermaidCache {
    /// Starts a frame for `theme`; a new theme drops every card, so a colour
    /// change never serves a stale diagram.
    pub fn set_theme(&self, theme: u64) {
        let mut inner = self.inner.borrow_mut();
        if inner.theme != Some(theme) {
            inner.theme = Some(theme);
            inner.entries.clear();
        }
    }

    /// How many cards are held (tests).
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner.borrow().entries.len()
    }

    /// Whether no cards are held (tests).
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The last card stored for `source`; a hit moves it to the back.
    pub fn get(&self, source: &str) -> Option<rune::El> {
        let mut inner = self.inner.borrow_mut();
        let at = inner.entries.iter().position(|(key, _)| key == source)?;
        let entry = inner.entries.remove(at)?;
        let card = entry.1.clone();
        inner.entries.push_back(entry);
        self.hits.set(self.hits.get().saturating_add(1));
        Some(card)
    }

    /// Stores `diagram` for `source`, replacing and reordering a duplicate.
    pub fn put(&self, source: &str, diagram: rune::El) {
        let mut inner = self.inner.borrow_mut();
        if let Some(at) = inner.entries.iter().position(|(key, _)| key == source) {
            inner.entries.remove(at);
        }
        inner.entries.push_back((source.to_owned(), diagram));
        while inner.entries.len() > MERMAID_CACHE_ENTRIES {
            inner.entries.pop_front();
        }
        self.writes.set(self.writes.get().saturating_add(1));
    }

    /// How many lookups found a card (E-06's reuse count, tests).
    #[cfg(test)]
    pub fn hits(&self) -> usize {
        self.hits.get()
    }

    /// How many cards were rendered and stored (one per source and theme, tests).
    #[cfg(test)]
    pub fn writes(&self) -> usize {
        self.writes.get()
    }
}

impl lmdv_render::MermaidCache for MermaidCache {
    fn get(&self, source: &str) -> Option<rune::El> {
        MermaidCache::get(self, source)
    }

    fn put(&self, source: &str, diagram: rune::El) {
        MermaidCache::put(self, source, diagram);
    }
}

/// One asset write in flight: only its tab and document are remembered. The
/// link is inserted at that tab's *current* caret when the worker answers, so
/// typing between the paste and the completion is never overwritten (OI-216).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingAssetInsert {
    pub(crate) tab: TabId,
    pub(crate) doc: DocumentId,
    /// The source field's selection anchor when the asset was requested. A
    /// later answer restores the caret there before inserting when the field
    /// has not moved; otherwise the current caret wins.
    pub(crate) caret: usize,
}

pub struct EditorState {
    pub scratch: TextEdit,
    /// Source pane share of the split (`0.2..=0.8`).
    pub split: f32,
    /// The live preview is on (hidden automatically below 760 pt).
    pub preview_visible: bool,
    /// Below 760 pt the user asked for the preview on its own.
    pub preview_narrow: bool,
    /// The open decision dialog.
    pub prompt: Option<Prompt>,
    /// Work to finish after a save, keyed by document.
    pub after_save: HashMap<DocumentId, AfterSave>,
    /// The exact text handed to the save job, so a save that lands after more
    /// typing records the right base hash (E-08).
    pub save_texts: HashMap<DocumentId, String>,
    /// A save generation per document, so a stale completion is ignored.
    pub saves: crate::jobs::GenerationTracker,
    /// Save as paths waiting for their collision probe (E-12).
    pub save_as: SaveAsState,
    /// Every dirty document must save before the window closes.
    pub close_on_clean: bool,
    /// Documents whose CloseWindow save, or Save As dialog, is still pending.
    pub close_pending: BTreeSet<DocumentId>,
    /// The aggregate quit's documents and save cursor (P4-02a).
    pub quit: QuitGuard,
    /// The last watcher sequence this window consumed.
    pub watch_seq: u64,
    /// The saved check's expiry on the virtual clock.
    pub saved_flash_until: Option<f64>,
    /// The expiry wake has been requested.
    pub saved_flash_armed: bool,
    /// Reading panes to restore when no tab is editing: the editing tab and
    /// (browser, outline, outline_hidden). Edit mode hides them (E-02).
    pub saved_panes: Option<(TabId, bool, bool, bool)>,
    /// The go-to-line prompt (E-31), window-level and transient.
    pub goto_line: Option<crate::edit_ui::GotoLine>,
    /// The format bar's open Insert/Tools menu (E-22), window-level and
    /// transient: a tab switch or leaving edit mode closes it.
    pub format_menu: Option<crate::edit_ui::FormatMenu>,
    /// The journal kind the next block-field change belongs to (typing,
    /// deleting or a discrete paste), set by the field's key handler.
    pub block_kind: lmdv_edit::BlockEditKind,
    /// When Escape last left the source field, for the Esc-then-Tab leave
    /// gesture (E-33). Cleared once the Tab is handled or leaves the window.
    pub last_escape_at: Option<Instant>,
    /// The source viewport's latest report, shared with its `on_scroll_offset`
    /// (E-07).
    pub scroll: Rc<Cell<ScrollSnapshot>>,
    /// Where the source's first visible line sits, measured by the view.
    pub editor_top: Rc<Cell<EditorTop>>,
    /// The visible source field's exact visual lines (E-07), measured by the
    /// view with the field's own font, spans and wrap width.
    pub visual: RefCell<VisualCache>,
    /// The preview blocks around the editor's top and caret, measured by the
    /// reader view.
    pub preview: RefCell<PreviewGeometry>,
    /// The virtual rows the block-mode source is showing.
    pub visible_blocks: Option<Range<usize>>,
    /// OI-102: the recipe the source view leaves so a row's live layout callback
    /// can re-measure a newly visible block without re-running the view.
    pub row_probe: Cell<Option<RowProbe>>,
    /// OI-102: each block row's live layout report, keyed by block index, so a
    /// first-row crossing can measure the row after a virtual remount without a
    /// view pass. Bounded by the rows the virtual window has mounted.
    pub row_layouts: RefCell<HashMap<usize, RowLayout>>,
    /// OI-102 (tests): first-row crossings that had no live measurement and so
    /// had to ask for a view pass; tests compare its delta across a scroll.
    #[cfg(test)]
    pub view_pass_requests: Cell<u32>,
    /// The last source offset `poll` synced from.
    pub last_offset: Option<f32>,
    /// The line the caret was on at the last sync.
    pub last_caret: Option<usize>,
    /// The last editor→preview mapping, for tests and evidence.
    pub last_sync: Option<PreviewSync>,
    /// A parse completion asks for a caret reveal.
    pub reveal_pending: bool,
    /// Editor scrolls until this clock time keep revealing the caret block
    /// (the original's 300 ms `revealUntil`).
    pub reveal_until: f64,
    /// Scroll reports are ignored until this instant after entering edit mode.
    pub sync_suppressed_until: Option<Instant>,
    /// The Linux spellchecker's debounce, worker and last ranges (ADR-008).
    pub spell: SpellState,
    /// The failed preview parse already announced for a tab (E-05), so one
    /// failure shows one notice and a good parse re-arms it.
    pub preview_error: Option<(TabId, String)>,
    /// Watcher reloads whose read is compared with the buffer before it
    /// replaces anything (R-21). A quiet reload whose text is unchanged only
    /// updates the saved baseline.
    pub compare_reloads: BTreeSet<DocumentId>,
    /// E-15's reopen checks whose read is compared before it can touch a
    /// buffer. Disjoint from `compare_reloads`.
    pub reopen_checks: BTreeSet<DocumentId>,
    /// E-15(c): the tab whose source viewport must reveal the line a `--line`
    /// or a search hit named, once that tab is in front.
    pub line_reveal: Option<TabId>,
    /// E-28: the `/` menu's caret anchor, in window points, as the view read it
    /// from the focused field's last drawn caret. `None` keeps the menu in the
    /// pane (a frame before the caret was measured).
    pub slash_anchor: Cell<Option<[f32; 4]>>,
    /// E-06: the preview's rendered diagrams, keyed by source and theme.
    pub mermaid: MermaidCache,
    /// E-35: where the pointer last was over a preview block, window points.
    pub preview_point: Cell<Option<[f32; 2]>>,
    /// E-35: the block index under that pointer, for the padding fallback.
    pub preview_block: Cell<Option<usize>>,
    /// OI-216: asset writes in flight, keyed by job id.
    pub asset_inserts: HashMap<JobId, PendingAssetInsert>,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            scratch: TextEdit::default(),
            split: SPLIT_DEFAULT,
            preview_visible: true,
            preview_narrow: false,
            prompt: None,
            after_save: HashMap::new(),
            save_texts: HashMap::new(),
            saves: crate::jobs::GenerationTracker::default(),
            save_as: SaveAsState::default(),
            close_on_clean: false,
            close_pending: BTreeSet::new(),
            quit: QuitGuard::default(),
            watch_seq: 0,
            saved_flash_until: None,
            saved_flash_armed: false,
            saved_panes: None,
            goto_line: None,
            format_menu: None,
            block_kind: lmdv_edit::BlockEditKind::Typing,
            last_escape_at: None,
            scroll: Rc::new(Cell::new(ScrollSnapshot::default())),
            editor_top: Rc::new(Cell::new(EditorTop::default())),
            visual: RefCell::new(VisualCache::default()),
            preview: RefCell::new(PreviewGeometry::default()),
            visible_blocks: None,
            row_probe: Cell::new(None),
            row_layouts: RefCell::new(HashMap::new()),
            #[cfg(test)]
            view_pass_requests: Cell::new(0),
            last_offset: None,
            last_caret: None,
            last_sync: None,
            reveal_pending: false,
            reveal_until: 0.0,
            sync_suppressed_until: None,
            spell: SpellState::default(),
            preview_error: None,
            compare_reloads: BTreeSet::new(),
            reopen_checks: BTreeSet::new(),
            line_reveal: None,
            slash_anchor: Cell::new(None),
            mermaid: MermaidCache::default(),
            preview_point: Cell::new(None),
            preview_block: Cell::new(None),
            asset_inserts: HashMap::new(),
        }
    }
}

impl WindowState {
    /// Whether the active document can enter edit mode.
    pub fn editor_available(&self) -> bool {
        self.active_tab().is_some_and(|tab| tab.document().is_some_and(|doc| is_ready(doc)))
    }

    /// The window's rendered-diagram cache (E-06).
    pub(crate) fn mermaid_cache(&self) -> &MermaidCache {
        &self.editor.mermaid
    }

    /// The split's drag state, for the divider.
    pub fn editor_split(&self) -> f32 {
        self.editor.split.clamp(SPLIT_MIN, SPLIT_MAX)
    }

    /// Sets the split after a divider drag.
    pub fn set_editor_split(&mut self, split: f32) {
        if split.is_finite() {
            self.editor.split = split.clamp(SPLIT_MIN, SPLIT_MAX);
        }
    }

    /// Shows or hides the live preview (E-02's narrow-window toggle).
    pub fn toggle_preview(&mut self) {
        self.editor.preview_visible = !self.editor.preview_visible;
    }

    /// Below 760 pt: show the preview in place of the source (E-02).
    pub fn show_narrow_preview(&mut self) {
        self.editor.preview_narrow = true;
        self.editor.preview_visible = true;
    }

    /// Below 760 pt: return to the source.
    pub fn hide_narrow_preview(&mut self) {
        self.editor.preview_narrow = false;
    }

    /// The `on_edit` accessor: the active editor's field, or a harmless scratch.
    ///
    /// In block mode this is the active block's field; the caret at the top is
    /// the block the session focused on entry or last moved to.
    pub(crate) fn active_editor_edit(&mut self) -> &mut TextEdit {
        let active = self.active;
        let tabs = &mut self.tabs;
        if let Some(tab) = tabs.get_mut(active)
            && let Some(editor) = tab.view.editor.as_mut()
        {
            if editor.block_mode_active() {
                let index = editor.active_block().unwrap_or(0);
                editor.set_active_block(Some(index));
                if let Some(field) = editor.block_editor_mut().and_then(|blocks| blocks.block_mut(index)) {
                    return field;
                }
            } else {
                return &mut editor.edit;
            }
        }
        &mut self.editor.scratch
    }

    /// `Ctrl+E`: edit, or return to reading (E-01/E-13).
    pub(crate) fn toggle_editor_mode(&mut self, tx: &mut Tx) {
        if self.active_tab().is_some_and(|tab| tab.view.mode == Mode::Editor) {
            self.request_leave_editor(tx);
        } else {
            self.enter_editor(None, tx);
        }
    }

    /// Enters edit mode for the active document, optionally from draft text.
    pub(crate) fn enter_editor(&mut self, text_override: Option<String>, tx: &mut Tx) -> bool {
        self.editor.last_escape_at = None;
        self.ui.block_menu = None;
        self.section_line.reset();
        // Editing is not reading: the j/k target, the `g g` window and the
        // pinned heading do not belong to the source field (R-06–R-09).
        self.reading_keys.reset();
        self.reading.landing = None;
        self.reading.landing_flash = None;
        let Some(tab) = self.active_tab() else { return false };
        let Some(doc) = tab.document().cloned() else {
            self.notice(lmdv_i18n::t!("msg.openDocFirst"));
            return false;
        };
        if tab.view.editor.is_some() {
            self.focus_editor_field(tx);
            return true;
        }
        let from_draft = text_override.is_some();
        // OI-073: a crash draft of a deleted or unreadable file is the only
        // copy of its text. Restore it even though the file itself could not
        // be read; the document becomes a normal dirty buffer and the first
        // save offers Save again.
        let recovering = from_draft && matches!(*doc.status.borrow(), DocStatus::Error(_) | DocStatus::Gone);
        if !is_ready(&doc) && !recovering {
            self.notice(lmdv_i18n::t!("msg.docLoading"));
            return false;
        }
        let tab_id = tab.id;
        self.reset_scroll_sync();
        if let Err(error) = doc.acquire_edit(self.id(), tab_id) {
            self.editor.prompt = Some(Prompt::LeaseHeld { holder: error.holder });
            return false;
        }
        let base = doc.snapshot().to_string();
        let eol = doc.text().eol();
        let text = text_override.unwrap_or_else(|| base.clone());
        let previous_find =
            self.active_tab().map(|tab| (tab.view.find_bar.query.text.clone(), tab.view.find_bar.replace.text.clone()));
        let mut session = EditorSession::new(&text, eol);
        // A new session has its own revisions; stale ranges must not paint.
        self.editor.spell.reset();
        if let Some((query, replace)) = previous_find {
            session.find.query = query;
            session.find.replace = replace;
        }
        session.set_doc_revision(doc.revision());
        session.set_base_revision(doc.revision());
        if !from_draft {
            session.edit.set_caret(self.reading_caret(&doc).unwrap_or(0));
        }
        // The layout is chosen once, here: `Block` always, `Auto` above the
        // measured threshold. It never flips while this session is open.
        crate::block_ui::apply_large_file_mode(self.shared().prefs().editor.large_file_mode, &mut session);
        crate::block_ui::prime_editor_focus(&mut session);
        let block_focus = session.block_mode_active().then(|| session.active_block()).flatten();
        let revision = if text != base { doc.replace_all(&text, eol) } else { doc.revision() };
        if recovering {
            // The draft now is the document: the reader and the editor draw it
            // as a normal dirty buffer, and the failed load is explained by the
            // dirty marker and the next save's Save again.
            *doc.status.borrow_mut() = DocStatus::Ready;
        }
        session.set_doc_revision(revision);
        let dirty = doc.is_dirty();
        if let Some(tab) = self.active_tab_mut() {
            tab.view.mode = Mode::Editor;
            tab.view.reader_find.close();
            tab.view.slash_menu = crate::edit_ui::SlashMenu::default();
            tab.view.wiki_menu = crate::edit_ui::WikiMenu::default();
            tab.view.editor = Some(session);
            tab.view.edit_base = Some(base);
            tab.view.dirty = dirty;
            tab.view.preview_pending = false;
            tab.view.preview_due = None;
            tab.view.draft_pending = dirty;
            tab.view.draft_due = None;
            tab.view.disk_changed = false;
        }
        self.editor.prompt = None;
        self.reading.pending = None;
        self.sync_editor_panes();
        self.sync_editor_titles();
        match block_focus {
            Some(index) => self.focus_block(index, tx),
            None => tx.focus("editor-source", false),
        }
        if !from_draft {
            // E-03: the source starts at the reading position; reveal it once
            // the field's first frame has measured the rows.
            self.editor.line_reveal = Some(tab_id);
        }
        // The field's first scroll settling must not move the preview off the
        // reading position (E-03/E-07).
        self.suppress_scroll_sync();
        true
    }

    /// Ignores source scroll settling for the entry window (E-07), used after
    /// entering edit mode and when an editing tab comes back.
    pub(crate) fn suppress_scroll_sync(&mut self) {
        self.editor.sync_suppressed_until = Some(Instant::now() + ENTRY_SUPPRESS);
    }

    /// Clears the editor→preview sync bookkeeping for a new edit session or a
    /// tab switch (the scroll cell belongs to the window, not the tab).
    pub(crate) fn reset_scroll_sync(&mut self) {
        self.editor.scroll.set(ScrollSnapshot::default());
        self.editor.editor_top.set(EditorTop::default());
        self.editor.visual.borrow_mut().clear();
        *self.editor.preview.borrow_mut() = PreviewGeometry::default();
        self.editor.visible_blocks = None;
        self.editor.row_probe.set(None);
        self.editor.row_layouts.borrow_mut().clear();
        self.editor.last_offset = None;
        self.editor.last_caret = None;
        self.editor.last_sync = None;
        self.editor.reveal_pending = false;
        self.editor.reveal_until = 0.0;
        self.editor.sync_suppressed_until = None;
    }

    /// The caret a first edit should start at (E-03).
    ///
    /// An explicit `--line` (a launch, a search hit, a reopened position) wins:
    /// the caret goes to that file line. Otherwise the editor starts at the
    /// first preview block at or above the reading top — the block being read,
    /// from the reader's own measured block (`reading_block`) — and only a
    /// document without that measurement falls back to the heading above the
    /// viewport.
    fn reading_caret(&self, doc: &Document) -> Option<usize> {
        let tab = self.active_tab()?;
        let line = tab.view.line.map(|line| line.saturating_sub(1)).or_else(|| {
            let model = tab.view.reader.as_ref()?;
            self.reading
                .reader_block
                .get()
                .and_then(|index| model.block_spans.get(index))
                .map(|span| span.line)
                .or_else(|| {
                    let heading = self.reading.viewport_anchor.get()?.heading?;
                    model.headings.get(heading).map(|heading| heading.line)
                })
        })?;
        let buffer = doc.text();
        let line = line.min(buffer.line_count().saturating_sub(1));
        Some(buffer.line_start(line).min(buffer.text().len()))
    }

    /// Leaves edit mode, flushing the draft and releasing the lease.
    pub(crate) fn leave_editor(&mut self, tx: &mut Tx) {
        self.editor.last_escape_at = None;
        self.ui.block_menu = None;
        self.flush_active_draft();
        let Some(doc) = self.active_tab().and_then(Tab::document).cloned() else { return };
        let tab_id = self.active_tab().map(|tab| tab.id);
        if let Some(tab_id) = tab_id {
            doc.release_edit(EditLease { window: self.id(), tab: tab_id });
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.view.mode = Mode::Viewer;
            tab.view.editor = None;
            tab.view.edit_base = None;
            tab.view.preview_pending = false;
            tab.view.preview_due = None;
            tab.view.dirty = doc.is_dirty();
            tab.view.find_bar.open = false;
            tab.view.slash_menu = crate::edit_ui::SlashMenu::default();
            tab.view.wiki_menu = crate::edit_ui::WikiMenu::default();
        }
        self.editor.goto_line = None;
        self.editor.format_menu = None;
        self.editor.prompt = None;
        self.editor.spell.reset();
        self.reset_scroll_sync();
        self.sync_editor_panes();
        self.sync_editor_titles();
        // The reading view is back: the line may show once the page settles, and
        // the reading time is counted from the model the edit produced.
        self.section_line.reset();
        self.reading_keys.reset();
        self.reading.landing = None;
        self.reading.landing_flash = None;
        self.refresh_reading_stats();
        tx.wake_at(self.ui.last_now + crate::section::SECTION_SETTLE_SECONDS + 0.02);
        tx.blur();
    }

    /// Hides the reading panes while the active tab edits, and restores them
    /// when it returns to reading (E-02).
    pub(crate) fn sync_editor_panes(&mut self) {
        let editing = self.active_tab().is_some_and(|tab| tab.view.mode == Mode::Editor);
        if editing {
            if self.editor.saved_panes.is_none()
                && let Some(tab) = self.active_tab()
            {
                self.editor.saved_panes =
                    Some((tab.id, self.left.is_open(), self.right.is_open(), tab.view.outline_hidden));
            }
            self.left.set_open(false);
            self.right.set_open(false);
            if let Some(tab) = self.active_tab_mut() {
                tab.view.outline_hidden = true;
            }
        } else if let Some((tab_id, left, right, outline_hidden)) = self.editor.saved_panes.take() {
            self.left.set_open(left);
            self.right.set_open(right);
            // Only the tab that was editing gets its own outline choice back;
            // another tab keeps the preference it already had.
            if let Some(tab) = self.active_tab_mut().filter(|tab| tab.id == tab_id) {
                tab.view.outline_hidden = outline_hidden;
            }
            self.sync_outline();
        }
    }

    /// `Ctrl+E` while dirty: ask before discarding (E-13).
    fn request_leave_editor(&mut self, tx: &mut Tx) {
        let dirty = self.active_tab().is_some_and(|tab| tab.view.dirty);
        if !dirty {
            self.leave_editor(tx);
            return;
        }
        if let Some(doc) = self.active_document_id() {
            self.flush_active_draft();
            self.editor.prompt = Some(Prompt::DiscardEdit { doc });
        }
    }

    /// The E-13 prompt's **Discard** action: reload the saved text into the
    /// preview, remove the draft and leave edit mode.
    pub(crate) fn prompt_discard_edit(&mut self, tx: &mut Tx) {
        self.editor.prompt = None;
        self.discard_editor(tx);
    }

    /// Discards the editor buffer and returns to the saved text.
    fn discard_editor(&mut self, tx: &mut Tx) {
        let Some(doc) = self.active_tab().and_then(Tab::document).cloned() else { return };
        let base = self.active_tab().and_then(|tab| tab.view.edit_base.clone());
        if let Some(base) = base {
            let eol = doc.saved.borrow().eol;
            doc.replace_all(&base, eol);
        }
        if let Some(key) = draft_key(&doc) {
            self.shared.queue_store(StorePatch::RemoveDraft(key));
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.view.dirty = doc.is_dirty();
            tab.view.draft_written = false;
        }
        self.leave_editor(tx);
    }

    /// Applies the bound field's text to the shared document after an edit
    /// (`on_input_change`; a common prefix/suffix delta). In block mode the
    /// edited field is committed into the block journal first, so preview,
    /// undo, drafts and the dirty check all see the same source.
    pub(crate) fn editor_changed(&mut self) {
        let kind = std::mem::replace(&mut self.editor.block_kind, lmdv_edit::BlockEditKind::Typing);
        let Some(doc) = self.active_tab().and_then(Tab::document).cloned() else { return };
        let Some(tab) = self.active_tab_mut() else { return };
        let Some(editor) = tab.view.editor.as_mut() else { return };
        let committed = editor.block_mode_active()
            && editor.active_block().is_some_and(|index| editor.commit_block_as(index, kind));
        if !committed {
            editor.note_edit();
        }
        let text = editor.text().to_owned();
        let old = doc.text().text().to_owned();
        if text != old {
            let (start, old_end, new_end) = change_range(&old, &text);
            doc.apply(start..old_end, &text[start..new_end]);
            editor.set_doc_revision(doc.revision());
        }
        let dirty = tab.view.edit_base.as_deref() != Some(text.as_str());
        tab.view.dirty = dirty;
        tab.view.preview_pending = true;
        tab.view.preview_due = None;
        tab.view.draft_pending = true;
        tab.view.draft_due = None;
        tab.view.disk_changed = false;
        self.refresh_find_hits();
        self.refresh_slash_menu();
        self.refresh_wiki_menu();
    }

    /// `Return` in the source field: a paragraph break, not a submit (6.2).
    pub(crate) fn editor_insert_newline(&mut self) {
        let Some(tab) = self.active_tab_mut() else { return };
        let Some(editor) = tab.view.editor.as_mut() else { return };
        editor.insert("\n");
        self.editor_changed();
    }

    /// A paste with a picture on the clipboard, in edit mode (E-36).
    ///
    /// Retained for API and test stability: the source field now uses the
    /// worker-backed [`Self::editor_paste_asset_content`] (OI-216), but this
    /// synchronous adapter is still part of the crate's interface.
    #[allow(dead_code)]
    pub(crate) fn editor_paste_content(&mut self, content: &rune::ClipboardContent, tx: &mut Tx) -> bool {
        let Some(image) = content.image() else { return false };
        let Some(doc) = self.active_tab().and_then(Tab::document).cloned() else { return true };
        let Some(root) = self.document_root(&doc) else {
            self.pasted_image_notice();
            return true;
        };
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        match lmdv_io::assets::save_pasted_image(&root, image.png(), now_ms) {
            Ok(saved) => {
                self.insert_image_markdown(&saved);
            }
            Err(error) => {
                let text = lmdv_i18n::t!("msg.imagePasteFailed", "err" => error.to_string());
                self.show_notice(text, NoticeKind::Error, None, NOTICE_SECONDS);
            }
        }
        tx.wake_at(self.ui.last_now + PREVIEW_DEBOUNCE);
        true
    }

    /// A file drop with images over the source, in edit mode (E-36).
    ///
    /// Retained for API and test stability; the source field now uses the
    /// worker-backed [`Self::editor_drop_asset_images`] (OI-216).
    #[allow(dead_code)]
    pub(crate) fn editor_drop_images(&mut self, files: &[PathBuf], tx: &mut Tx) -> bool {
        let images: Vec<PathBuf> =
            files.iter().filter(|path| lmdv_io::assets::is_supported_image(path)).cloned().collect();
        if images.is_empty() {
            return false;
        }
        let Some(doc) = self.active_tab().and_then(Tab::document).cloned() else { return true };
        let Some(root) = self.document_root(&doc) else {
            self.pasted_image_notice();
            return true;
        };
        for file in images {
            match lmdv_io::assets::save_dropped_image(&root, &file) {
                Ok(saved) => {
                    self.insert_image_markdown(&saved);
                }
                Err(error) => {
                    let text = lmdv_i18n::t!("msg.imageDropFailed", "err" => error.to_string());
                    self.show_notice(text, NoticeKind::Error, None, NOTICE_SECONDS);
                }
            }
        }
        tx.wake_at(self.ui.last_now + PREVIEW_DEBOUNCE);
        true
    }

    /// Inserts a saved picture's `![](assets/…)` at the caret and focuses the
    /// source again (E-36).
    fn insert_image_markdown(&mut self, saved: &lmdv_io::assets::SavedAsset) -> bool {
        let markdown = lmdv_io::assets::image_markdown(saved);
        let Some(editor) = self.active_tab().and_then(|tab| tab.view.editor.as_ref()) else { return false };
        if editor.block_mode_active() && editor.active_block().is_none() {
            return false;
        }
        self.active_editor_edit().insert(&markdown);
        self.editor_changed();
        true
    }

    /// L-09's prompt, reused for a picture dropped or pasted into text that has
    /// no file yet: the relative `assets/` link needs a folder first.
    fn pasted_image_notice(&mut self) {
        let action = self.active_document_id().map(NoticeAction::SaveAs);
        self.show_notice(lmdv_i18n::t!("msg.pastedLink").to_owned(), NoticeKind::Info, action, NOTICE_SECONDS);
    }

    /// OI-216: the asynchronous paste path used by the source field.
    ///
    /// The destination and Markdown link are planned in the handler (pure),
    /// the bytes are written by [`crate::jobs::JobHub::store_asset`] on a
    /// worker, and the link is inserted only when that job succeeds. A paste
    /// with no picture returns `false` so Rune's own field paste runs.
    pub(crate) fn editor_paste_asset_content(&mut self, content: &rune::ClipboardContent, _tx: &mut Tx) -> bool {
        let Some(image) = content.image() else { return false };
        let Some(tab) = self.active_tab().map(|tab| tab.id) else { return true };
        let Some(doc) = self.active_tab().and_then(Tab::document).cloned() else { return true };
        let path = match doc.key.borrow().path() {
            Some(path) => path.to_path_buf(),
            None => {
                self.pasted_image_notice();
                return true;
            }
        };
        let caret =
            self.active_tab().and_then(|tab| tab.view.editor.as_ref()).map_or(0, |editor| editor.selection().end);
        let plan = crate::asset_manager::plan(&path, "pasted", "png");
        let name = asset_name(&plan);
        let job = self.shared.jobs().store_asset(
            self.worker().clone(),
            doc.id,
            tab,
            path,
            name,
            crate::jobs::AssetSource::Bytes(image.png().to_vec()),
        );
        self.editor.asset_inserts.insert(job, PendingAssetInsert { tab, doc: doc.id, caret });
        true
    }

    /// OI-216: the asynchronous drop path used by the source field.
    ///
    /// Each supported image is planned on the UI thread and handed to one
    /// worker, which reads it through `PathPolicy` and stores it. `false`
    /// leaves a non-image drop to the window root's Markdown handling.
    pub(crate) fn editor_drop_asset_images(&mut self, files: &[PathBuf], _tx: &mut Tx) -> bool {
        let images: Vec<PathBuf> =
            files.iter().filter(|path| lmdv_io::assets::is_supported_image(path)).cloned().collect();
        if images.is_empty() {
            return false;
        }
        let Some(tab) = self.active_tab().map(|tab| tab.id) else { return true };
        let Some(doc) = self.active_tab().and_then(Tab::document).cloned() else { return true };
        let path = match doc.key.borrow().path() {
            Some(path) => path.to_path_buf(),
            None => {
                self.pasted_image_notice();
                return true;
            }
        };
        let caret =
            self.active_tab().and_then(|tab| tab.view.editor.as_ref()).map_or(0, |editor| editor.selection().end);
        for file in images {
            let stem = file.file_stem().and_then(|stem| stem.to_str()).unwrap_or("image");
            let extension = file.extension().and_then(|extension| extension.to_str()).unwrap_or("png");
            let plan = crate::asset_manager::plan(&path, stem, extension);
            let job = self.shared.jobs().store_asset(
                self.worker().clone(),
                doc.id,
                tab,
                path.clone(),
                asset_name(&plan),
                crate::jobs::AssetSource::File(file),
            );
            self.editor.asset_inserts.insert(job, PendingAssetInsert { tab, doc: doc.id, caret });
        }
        true
    }

    /// Applies one asset-store completion: insert its link at the caret of the
    /// tab that asked for it, or show a notice if the store failed (OI-216).
    pub(crate) fn finish_asset_insert(
        &mut self,
        job: JobId,
        doc: DocumentId,
        tab: TabId,
        result: Result<String, String>,
        _tx: &mut Tx,
    ) -> bool {
        let Some(pending) = self.editor.asset_inserts.remove(&job) else { return false };
        let markdown = match result {
            Ok(markdown) => markdown,
            Err(error) => {
                self.notice_kind(lmdv_i18n::t!("msg.assetStoreFailed", "err" => error), NoticeKind::Error);
                return true;
            }
        };
        if pending.doc != doc || pending.tab != tab {
            return true;
        }
        let Some(index) =
            self.tabs.iter().position(|candidate| candidate.id == tab && candidate.document_id() == Some(doc))
        else {
            return true;
        };
        if self.tabs[index].view.mode != Mode::Editor || self.tabs[index].view.editor.is_none() {
            return true;
        }
        // Restore the captured caret when the field has not moved since the
        // paste; if the user typed meanwhile, keep their caret and insert there.
        if let Some(editor) =
            self.tabs[index].view.editor.as_mut().filter(|editor| editor.selection().end == pending.caret)
        {
            editor.set_selection(pending.caret..pending.caret);
        }
        let previous = self.active;
        self.active = index;
        let inserted = self.insert_image_markdown_text(&markdown);
        if inserted {
            self.editor_changed();
        }
        self.active = previous;
        inserted
    }

    /// Insert raw Markdown at the active source caret, generic over the link's
    /// origin (`insert_image_markdown` keeps the `SavedAsset` adapter).
    fn insert_image_markdown_text(&mut self, markdown: &str) -> bool {
        let Some(editor) = self.active_tab().and_then(|tab| tab.view.editor.as_ref()) else { return false };
        if editor.block_mode_active() && editor.active_block().is_none() {
            return false;
        }
        self.active_editor_edit().insert(markdown);
        true
    }

    /// Editor-local chords win over the editor (6.2).
    pub(crate) fn editor_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        // Any key other than Tab cancels an armed Escape (E-33).
        if event.key != Key::Tab && event.key != Key::Escape {
            self.editor.last_escape_at = None;
        }
        if self.editor_ui_key(event, tx) {
            // An Escape that closed a panel or menu is not the arm gesture.
            if event.key == Key::Escape {
                self.editor.last_escape_at = None;
            }
            return true;
        }
        // E-33: Tab always indents the source, never toggles focus. Block fields
        // handle it with their own index in `block_key`; this is the single
        // field. After Escape, the same Tab leaves the editor instead.
        if crate::indent::plain_tab(event) {
            if self.escape_then_tab(tx) {
                return true;
            }
            let block_mode = self
                .active_tab()
                .and_then(|tab| tab.view.editor.as_ref())
                .is_some_and(|editor| editor.block_mode_active());
            if block_mode {
                // `block_key` already indented it; never let Rune's focus
                // traversal see a source Tab.
                return true;
            }
            return self.editor_tab(event.mods.shift);
        }
        if event.key == Key::Escape {
            let selection = self.active_tab().and_then(|tab| tab.view.editor.as_ref()).map(EditorSession::selection);
            if let Some(selection) = selection.filter(|selection| !selection.is_empty()) {
                // E-33: the first Escape clears a selection; the next one arms
                // the leave gesture, so a panel, menu or selection takes one
                // Escape of its own.
                self.editor.last_escape_at = None;
                if let Some(editor) = self.active_tab_mut().and_then(|tab| tab.view.editor.as_mut()) {
                    editor.set_selection(selection.end..selection.end);
                }
                return true;
            }
            // Keep the caret where it is and let the next Tab leave. Blurring
            // here would let Rune's focus fallback take a control, whose Tab
            // traversal runs before the app's global key router.
            self.editor.last_escape_at = Some(Instant::now());
            return true;
        }
        if event.is_command('e') && !event.mods.shift {
            self.toggle_editor_mode(tx);
            return true;
        }
        if event.is_command('s') {
            if event.mods.shift {
                self.request_save_as_active(tx);
            } else {
                self.request_save_active(tx);
            }
            return true;
        }
        if event.is_command('r') && !event.mods.shift {
            self.request_reload(tx);
            return true;
        }
        if event.is_command('w') {
            if event.mods.shift {
                self.request_close_window();
            } else {
                self.close_active_tab();
            }
            return true;
        }
        if event.key == Key::Function(5) {
            self.request_reload(tx);
            return true;
        }
        false
    }

    /// Tab/Shift+Tab in single-field mode: indent or outdent the selected lines
    /// as one undo step (E-33). The key is always consumed, so a no-op outdent
    /// at column 0 never moves focus.
    pub(crate) fn editor_tab(&mut self, outdent: bool) -> bool {
        let changed = {
            let Some(editor) = self.active_tab_mut().and_then(|tab| tab.view.editor.as_mut()) else { return true };
            if editor.block_mode_active() {
                return true;
            }
            editor.edit.undo_group(|edit| crate::indent::indent_with_tab(edit, outdent))
        };
        if changed {
            self.editor_changed();
        }
        true
    }

    /// Tab with nothing focused: within [`ESCAPE_TAB_WINDOW`] of Escape leaving
    /// the source, hand the keyboard to the toolbar's preview toggle (E-33).
    /// A stale timestamp lets Rune's own focus traversal handle Tab.
    pub(crate) fn escape_then_tab(&mut self, tx: &mut Tx) -> bool {
        let Some(at) = self.editor.last_escape_at.take() else { return false };
        if at.elapsed() > ESCAPE_TAB_WINDOW {
            return false;
        }
        tx.focus(crate::edit_ui::PREVIEW_TOGGLE_KEY, false);
        true
    }

    /// Saves the active document, if it has a file; pasted text gets Save as.
    pub(crate) fn request_save_active(&mut self, tx: &mut Tx) {
        let Some(doc) = self.active_document_id() else { return };
        self.request_save(doc, AfterSave::Dismiss, tx);
    }

    /// Recreates a file deleted while open (E-10's Save again).
    pub(crate) fn request_save_again(&mut self) {
        let Some(doc) = self.active_document_id() else { return };
        let path = self.shared.docs().get(doc).and_then(|document| document.key.borrow().path().map(Path::to_path_buf));
        if let Some(path) = path {
            self.start_save(doc, path, None, true, AfterSave::Dismiss);
        }
    }

    /// `Ctrl+Shift+S`: ask for a new path (E-11's save dialog).
    pub(crate) fn request_save_as_active(&mut self, tx: &mut Tx) {
        let Some(doc) = self.active_document_id() else { return };
        self.request_save_as(doc, AfterSave::Dismiss, tx);
    }

    /// Saves `doc` at its current path, or asks for one (E-08/E-11).
    pub(crate) fn request_save(&mut self, doc: DocumentId, after: AfterSave, tx: &mut Tx) {
        if self.editor.after_save.contains_key(&doc) || self.editor.save_as.pending.contains_key(&doc) {
            self.notice(lmdv_i18n::t!("msg.saveInProgress"));
            return;
        }
        let Some(document) = self.shared.docs().get(doc) else { return };
        let path = document.key.borrow().path().map(Path::to_path_buf);
        match path {
            Some(path) => self.start_save(doc, path, Some(document.saved.borrow().meta), false, after),
            None => self.request_save_as(doc, after, tx),
        }
    }

    /// Asks for a path and saves there (Save as).
    pub(crate) fn request_save_as(&mut self, doc: DocumentId, after: AfterSave, tx: &mut Tx) {
        let Some(document) = self.shared.docs().get(doc) else { return };
        let title = document.title.borrow().clone();
        let directory = self.save_as_folder(&document);
        let options = FileDialogOptions {
            title: lmdv_i18n::t!("tab.saveAs").to_owned(),
            directory,
            file_name: Some(suggested_file_name(&title)),
            ..FileDialogOptions::default()
        }
        .filter("Markdown", &MARKDOWN_EXTENSIONS);
        tx.save_file(options, move |state: &mut WindowState, result, _| match result {
            Ok(Some(path)) => state.save_as_chosen(doc, path, after),
            Ok(None) => {
                // Cancelling the path cancels a pending close or quit as well.
                state.abandon_quit();
                state.abandon_close();
            }
            Err(error) => {
                state.abandon_quit();
                state.abandon_close();
                state.notice(lmdv_i18n::t!("msg.saveDialogFailed", "err" => error));
            }
        });
    }

    /// The folder Save as opens in for `document` (E-11).
    ///
    /// A file saves beside itself. Pasted text has no folder of its own: it
    /// starts in the file browser's folder — the paste home — and in the user's
    /// Documents folder while the pane has no folder yet.
    pub fn save_as_folder(&self, document: &Document) -> Option<PathBuf> {
        let path = document.key.borrow().path().map(Path::to_path_buf);
        save_as_folder_for(path.as_deref(), self.browser.root(), documents_folder().as_deref())
    }

    /// A path came back from the Save as dialog (E-11/E-12).
    ///
    /// Nothing is written until a worker has probed the path: choosing a file
    /// another tab already shows must merge that view or stop, never leave two
    /// documents for one file.
    pub fn save_as_chosen(&mut self, doc: DocumentId, path: PathBuf, after: AfterSave) {
        if self.editor.after_save.contains_key(&doc) || self.editor.save_as.pending.contains_key(&doc) {
            self.notice(lmdv_i18n::t!("msg.saveInProgress"));
            return;
        }
        let Some(document) = self.shared.docs().get(doc) else { return };
        // The document's own file cannot collide with itself: no probe needed.
        if document.key.borrow().path() == Some(path.as_path()) {
            self.start_save(doc, path, None, true, after);
            return;
        }
        let generation = self.editor.save_as.probes.begin(doc);
        self.editor.save_as.pending.insert(doc, PendingSaveAs { path: path.clone(), after });
        let mailbox = self.save_as_mailbox();
        self.shared.jobs().probe(mailbox, doc, path, generation);
    }

    /// The private mailbox the Save as probes answer on.
    fn save_as_mailbox(&mut self) -> Arc<WorkerMailbox> {
        let waker = self.window_waker();
        if let Some(mailbox) = &self.editor.save_as.mailbox {
            // The host installs its waker after the window is built, so a
            // mailbox built before that would keep the quiet one: attach again.
            mailbox.attach(waker);
            return Arc::clone(mailbox);
        }
        let mailbox = Arc::new(WorkerMailbox::new(self.id()));
        mailbox.attach(waker);
        self.editor.save_as.mailbox = Some(Arc::clone(&mailbox));
        mailbox
    }

    /// Consumes the path probes' answers (E-12).
    fn poll_save_as_probes(&mut self) -> bool {
        let Some(mailbox) = self.editor.save_as.mailbox.clone() else { return false };
        let mut changed = false;
        for msg in mailbox.drain() {
            if let JobMsg::Probed { doc, generation, result, .. } = msg {
                changed |= self.finish_save_as_probe(doc, generation, result);
            }
        }
        changed
    }

    /// Decides a Save as once its probe answered: save, merge a clean duplicate
    /// view, or refuse (E-12).
    fn finish_save_as_probe(&mut self, doc: DocumentId, generation: u64, result: Result<FileMeta, ReadError>) -> bool {
        if !self.editor.save_as.probes.finish(doc, generation) {
            return false;
        }
        let Some(pending) = self.editor.save_as.pending.remove(&doc) else { return false };
        // The tab went away while the probe ran: nothing may be written.
        if self.shared.docs().get(doc).is_none() {
            return false;
        }
        let current_path =
            self.shared.docs().get(doc).and_then(|document| document.key.borrow().path().map(Path::to_path_buf));
        if current_path.as_deref() == Some(pending.path.as_path()) {
            self.start_save(doc, pending.path, None, true, pending.after);
            return true;
        }
        let duplicate = {
            let docs = self.shared.docs();
            // The identity covers symlinks, hard links and another spelling;
            // the exact path catches a document that is still loading.
            let by_identity = match &result {
                Ok(meta) => docs.find_identity(meta),
                Err(_) => None,
            };
            by_identity.or_else(|| docs.find_path(&pending.path)).map(|other| other.id).filter(|id| *id != doc)
        };
        let Some(other) = duplicate else {
            self.start_save(doc, pending.path, None, true, pending.after);
            return true;
        };
        let (dirty, elsewhere) = {
            let docs = self.shared.docs();
            docs.get(other).map_or((false, false), |document| (document.is_dirty(), !self.is_last_view(&document)))
        };
        let name = title_for_path(&pending.path);
        if dirty {
            self.notice(lmdv_i18n::t!("msg.saveAsOpenDirty", "name" => name));
            self.abandon_quit();
            self.abandon_close();
            return true;
        }
        if elsewhere {
            // E-12: a clean duplicate in another window is released, so this
            // save can take the file over. Only when no window can be asked
            // (it closed between the probe and now) does the warning remain.
            if self.release_elsewhere(other) {
                self.start_save(doc, pending.path, None, true, pending.after);
                return true;
            }
            self.notice(lmdv_i18n::t!("msg.saveAsOpenElsewhere", "name" => name));
            self.abandon_quit();
            self.abandon_close();
            return true;
        }
        // Clean and only here: release the duplicate's tab, then write; one
        // document for the file remains and it is this one.
        let tabs: Vec<TabId> =
            self.tabs.iter().filter(|tab| tab.document_id() == Some(other)).map(|tab| tab.id).collect();
        for tab in tabs {
            self.release_duplicate_view(tab);
        }
        self.start_save(doc, pending.path, None, true, pending.after);
        true
    }

    /// Closes a clean duplicate tab after a Save as merged its file (E-12) or
    /// a load merged two spellings of one file (OI-005).
    ///
    /// The tab is not a reopen place: the document it showed is still open, as
    /// the document that just took its file over.
    pub(crate) fn release_duplicate_view(&mut self, tab: TabId) {
        let stale_draft = {
            let Some(index) = self.tabs.iter().position(|candidate| candidate.id == tab) else { return };
            let Some(document) = self.tabs[index].document().cloned() else { return };
            (self.tabs[index].view.draft_written && !document.is_dirty() && self.is_last_view(&document))
                .then(|| draft_key(&document))
                .flatten()
        };
        if let Some(key) = stale_draft {
            self.shared.queue_store(StorePatch::RemoveDraft(key));
        }
        if let Some(tab) = self.tabs.iter_mut().find(|candidate| candidate.id == tab) {
            tab.view.dirty = false;
            tab.view.draft_written = false;
            tab.view.draft_pending = false;
        }
        self.close_tab_without_history(tab);
    }

    /// Asks the windows showing `doc` to close their clean views (E-12).
    ///
    /// The release is a same-thread message: the other window closes its views
    /// on its next poll. The write may start now; when it lands, this document
    /// is the file's one view. False when no live window can be asked, which
    /// keeps the warning as the fallback.
    fn release_elsewhere(&self, doc: DocumentId) -> bool {
        let targets = self.shared.windows_showing(doc, self.id());
        let mut delivered = false;
        for id in targets {
            delivered |= self.shared.post_window(id, UiMsg::ReleaseDocument { doc });
        }
        delivered
    }

    /// Closes this window's clean views of `doc` after another window's Save
    /// as takes the file over (E-12).
    ///
    /// A dirty buffer is never released: the other window's save then cannot
    /// be undone, but this window keeps its text and its draft, and the
    /// ordinary disk-change prompt decides what happens next.
    pub(crate) fn release_clean_views(&mut self, doc: DocumentId) -> bool {
        let Some(document) = self.shared.docs().get(doc) else { return false };
        let dirty = document.is_dirty();
        drop(document);
        if dirty {
            return false;
        }
        let tabs: Vec<TabId> =
            self.tabs.iter().filter(|tab| tab.document_id() == Some(doc)).map(|tab| tab.id).collect();
        if tabs.is_empty() {
            return false;
        }
        for tab in tabs {
            self.release_duplicate_view(tab);
        }
        // The released document may have been rekeyed away already; collect it
        // now, while no local `Rc` keeps it alive.
        self.shared.docs_mut().collect_unused();
        true
    }

    /// Starts a save job. `expected` is the last known metadata; `None`
    /// overwrites whatever is on disk (Save as, or Overwrite after a conflict).
    pub(crate) fn start_save(
        &mut self,
        doc: DocumentId,
        path: PathBuf,
        expected: Option<FileMeta>,
        create: bool,
        after: AfterSave,
    ) {
        let Some(document) = self.shared.docs().get(doc) else { return };
        // The editor owns the newest text (including uncommitted block fields).
        // `save_document` applies the line ending itself, so the text handed
        // to it stays LF (E-09): converting here too would double the CRs.
        let (text, eol) = match self.sync_editor_document(doc) {
            Some(editor) => (editor.text().to_owned(), editor.eol()),
            None => {
                let buffer = document.text();
                (buffer.text().to_owned(), buffer.eol())
            }
        };
        if after == AfterSave::Dismiss
            && !create
            && expected.is_some()
            && !document.is_dirty()
            && matches!(*document.status.borrow(), DocStatus::Ready)
            && document.key.borrow().path() == Some(path.as_path())
        {
            self.notice(lmdv_i18n::t!("msg.noChanges"));
            return;
        }
        let generation = self.editor.saves.begin(doc);
        self.editor.save_texts.insert(doc, text.clone());
        self.editor.after_save.insert(doc, after);
        self.shared.jobs().save(self.worker().clone(), doc, generation, path, text, eol, expected, create);
    }

    /// Commits the editor session's text into the document and returns it.
    fn sync_editor_document(&mut self, doc: DocumentId) -> Option<EditorSession> {
        let index = self.tabs.iter().position(|tab| tab.document_id() == Some(doc))?;
        let document = self.shared.docs().get(doc)?;
        let tab = self.tabs.get_mut(index)?;
        let editor = tab.view.editor.as_mut()?;
        editor.flush_blocks();
        let text = editor.text().to_owned();
        let current = document.text().text().to_owned();
        if text != current {
            let (start, old_end, new_end) = change_range(&current, &text);
            document.apply(start..old_end, &text[start..new_end]);
            editor.set_doc_revision(document.revision());
        }
        Some(editor.clone())
    }

    /// Handles a save completion. A viewer task tick owns its job; every other
    /// save is the editor's.
    pub(crate) fn handle_saved(
        &mut self,
        job: lmdv_core::JobId,
        doc: DocumentId,
        generation: u64,
        result: Result<lmdv_io::SaveOutcome, WriteError>,
        tx: &mut Tx,
    ) -> bool {
        if self.tasks.is_job(job) {
            return self.handle_task_saved(job, doc, generation, result).unwrap_or(false);
        }
        if !self.editor.saves.finish(doc, generation) {
            return false;
        }
        let Some(document) = self.shared.docs().get(doc) else {
            self.editor.after_save.remove(&doc);
            self.editor.save_texts.remove(&doc);
            return false;
        };
        match result {
            Ok(outcome) => {
                let old_path = document.key.borrow().path().map(Path::to_path_buf);
                let old_key = draft_key(&document);
                // E-11: pasted text's Back/Forward places are keyed `pasted:<id>`
                // (nav's `place_key`), not by the draft key; read it before the
                // rekey turns the document into a file.
                let old_place = match &*document.key.borrow() {
                    DocumentKey::Untitled(paste) => Some(format!("{}{}", crate::nav::PASTED_PREFIX, paste.0)),
                    DocumentKey::File(_) | DocumentKey::Start => None,
                };
                let new_path = outcome.path.clone();
                // The text actually written, not whatever the buffer holds if
                // the user typed again while the job ran.
                let saved_text = self.editor.save_texts.remove(&doc);
                let hash = saved_text.as_deref().map(hash_text).unwrap_or_else(|| document.hash());
                if old_path.as_deref() != Some(new_path.as_path()) {
                    self.shared.docs_mut().rekey(doc, DocumentKey::File(new_path.clone()));
                    *document.title.borrow_mut() = title_for_path(&new_path);
                    self.shared.watch_path(&new_path);
                    match &old_path {
                        Some(old) => {
                            self.shared.unwatch_path(old);
                            self.shared.rename_position(old, &new_path);
                            self.shared.rename_recent(old, &new_path);
                            self.rename_bookmarks(old, &new_path);
                            self.rename_history_paths(old, &new_path);
                            // OI-173: another window may show the same document
                            // and still name the old spelling in its places.
                            self.broadcast_document_rename(doc, old, &new_path);
                        }
                        None => {
                            // E-11: pasted text's Back/Forward places name the
                            // new file from here on.
                            if let Some(old_place) = old_place.as_deref() {
                                self.rename_history_keys(old_place, &new_path);
                            }
                        }
                    }
                }
                document.set_saved(outcome.meta, hash, new_path.clone());
                *document.status.borrow_mut() = DocStatus::Ready;
                // The atomic replace changed the inode; refresh the registry's
                // path/identity maps so watcher routing finds this document.
                self.shared.docs_mut().insert_ready(document.clone());
                document.ignore_writes_until.set(Some(Instant::now() + OWN_WRITE_SUPPRESS));
                document.last_local_write.set(Some(outcome.meta));
                self.shared.record_recent(new_path.clone(), crate::shared::unix_millis());
                self.shared.mark_draft_checked(doc);
                if let Some(old_key) = old_key {
                    self.shared.queue_store(StorePatch::RemoveDraft(old_key));
                }
                self.shared.queue_store(StorePatch::RemoveDraft(draft_key_for_path(&new_path)));
                let dirty = document.is_dirty();
                for tab in self.tabs.iter_mut().filter(|tab| tab.document_id() == Some(doc)) {
                    tab.refresh_title();
                    tab.view.dirty = dirty;
                    tab.view.disk_changed = false;
                    if let Some(text) = &saved_text {
                        tab.view.edit_base = Some(text.clone());
                    }
                    if !dirty {
                        tab.view.draft_pending = false;
                        tab.view.draft_due = None;
                        tab.view.draft_written = false;
                    }
                }
                if let Some(editor_tab) = self.tabs.iter_mut().find(|tab| tab.document_id() == Some(doc))
                    && let Some(editor) = editor_tab.view.editor.as_mut()
                {
                    editor.set_base_revision(document.revision());
                }
                self.sync_editor_titles();
                self.notice(lmdv_i18n::t!("msg.saved"));
                self.editor.saved_flash_until = Some(self.ui.last_now + SAVED_FLASH_SECONDS);
                self.editor.saved_flash_armed = false;
                let after = self.editor.after_save.remove(&doc).unwrap_or_default();
                if dirty {
                    // The user typed while the job ran: keep the window and
                    // the tab, and let the dirty guard ask again.
                    match after {
                        AfterSave::CloseTab(tab) => {
                            self.editor.prompt = Some(Prompt::CloseTab { tab, doc });
                        }
                        AfterSave::LeaveEditor => {
                            self.editor.prompt = Some(Prompt::DiscardEdit { doc });
                        }
                        AfterSave::CloseWindow => {
                            self.abandon_close();
                        }
                        AfterSave::Quit => {
                            self.abandon_quit();
                            self.notice(lmdv_i18n::t!("msg.quitCancelled"));
                        }
                        AfterSave::Dismiss => {}
                    }
                } else {
                    self.finish_after_save(doc, after, tx);
                }
                true
            }
            Err(error) => {
                self.editor.save_texts.remove(&doc);
                let mut after = self.editor.after_save.remove(&doc).unwrap_or_default();
                if after == AfterSave::Quit {
                    // One failed save cancels the whole quit; the conflict or
                    // delete question must not resume a half-finished plan
                    // when the user resolves it.
                    after = AfterSave::Dismiss;
                    self.abandon_quit();
                }
                match error {
                    WriteError::Conflict => {
                        self.editor.prompt = Some(Prompt::SaveConflict { doc, after });
                    }
                    WriteError::Deleted(_) => {
                        self.editor.prompt = Some(Prompt::FileDeleted { doc, after });
                    }
                    error => {
                        self.editor.close_on_clean = false;
                        self.notice(lmdv_i18n::t!("msg.saveFailed", "err" => error));
                        if after == AfterSave::CloseWindow {
                            self.editor.prompt = None;
                            self.abandon_close();
                        }
                    }
                }
                true
            }
        }
    }

    fn finish_after_save(&mut self, doc: DocumentId, after: AfterSave, tx: &mut Tx) {
        match after {
            AfterSave::Dismiss => {}
            AfterSave::LeaveEditor => self.leave_editor_for(doc),
            AfterSave::CloseTab(tab) => {
                self.close_tab_unchecked(tab);
            }
            AfterSave::CloseWindow => {
                self.editor.close_pending.remove(&doc);
                self.close_if_clean();
            }
            AfterSave::Quit => self.save_next_quit_document(tx),
        }
    }

    /// Leaves edit mode for `doc`, active or behind.
    pub(crate) fn leave_editor_for(&mut self, doc: DocumentId) {
        let Some(index) = self.tabs.iter().position(|tab| tab.document_id() == Some(doc)) else { return };
        if index == self.active {
            self.leave_editor(&mut Tx::default());
            return;
        }
        let tab_id = self.tabs[index].id;
        if let Some(document) = self.tabs[index].document().cloned() {
            document.release_edit(EditLease { window: self.id(), tab: tab_id });
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.view.mode = Mode::Viewer;
                tab.view.editor = None;
                tab.view.edit_base = None;
                tab.view.preview_pending = false;
                tab.view.preview_due = None;
                tab.view.dirty = document.is_dirty();
            }
        }
        self.sync_editor_titles();
    }

    fn close_if_clean(&mut self) {
        if self.editor.close_on_clean
            && self.editor.close_pending.is_empty()
            && !self.editor.after_save.values().any(|after| *after == AfterSave::CloseWindow)
            && !self.has_unsaved_documents()
        {
            self.editor.close_on_clean = false;
            self.issue_close();
        }
    }

    /// A close that could not finish leaves the window open: routing may use
    /// it again (T-25).
    fn abandon_close(&mut self) {
        for after in self.editor.after_save.values_mut() {
            if *after == AfterSave::CloseWindow {
                *after = AfterSave::Dismiss;
            }
        }
        self.editor.close_on_clean = false;
        self.editor.close_pending.clear();
        self.shared.set_window_closing(self.id(), false);
    }

    /// A quit that could not finish leaves every window open and routable.
    fn abandon_quit(&mut self) {
        for after in self.editor.after_save.values_mut() {
            if *after == AfterSave::Quit {
                *after = AfterSave::Dismiss;
            }
        }
        self.editor.quit.clear();
        self.editor.close_on_clean = false;
        self.shared.set_window_closing(self.id(), false);
    }

    /// Saves the quit plan's next document, one at a time, then quits.
    ///
    /// Pasted text has no path yet, so it asks for one; the dialog's callback
    /// resumes the plan. A document whose save is already in flight is never
    /// started twice: its completion is redirected to the quit instead.
    fn save_next_quit_document(&mut self, tx: &mut Tx) {
        loop {
            let Some(doc) = self.editor.quit.queue.pop_front() else {
                self.finish_quit();
                return;
            };
            let Some(document) = self.shared.docs().get(doc) else { continue };
            let pasted = matches!(*document.key.borrow(), DocumentKey::Untitled(_));
            if !pasted && !document.is_dirty() {
                continue;
            }
            if let Some(after) = self.editor.after_save.get_mut(&doc) {
                *after = AfterSave::Quit;
                return;
            }
            match document.key.borrow().path().map(Path::to_path_buf) {
                Some(path) => {
                    let expected = Some(document.saved.borrow().meta);
                    self.start_save(doc, path, expected, false, AfterSave::Quit);
                }
                None => self.request_save_as(doc, AfterSave::Quit, tx),
            }
            return;
        }
    }

    /// Ends a quit whose saves all landed, or asks again if a new document
    /// became dirty while the saves ran.
    fn finish_quit(&mut self) {
        let remaining = self.quit_documents();
        if !remaining.is_empty() {
            self.arm_quit_prompt(remaining);
            return;
        }
        self.editor.quit.clear();
        self.shared.set_quitting();
        self.ui.quit_requested = true;
    }

    /// Opens the aggregate quit question for `docs` in this window.
    fn arm_quit_prompt(&mut self, docs: Vec<CloseDoc>) {
        self.editor.quit.clear();
        self.editor.quit.docs = docs.iter().map(|doc| doc.id).collect();
        self.editor.quit.names = docs.iter().map(|doc| doc.title.clone()).collect();
        self.shared.set_window_closing(self.id(), true);
        self.editor.prompt = Some(Prompt::Quit);
        self.sync_registry();
    }

    /// The names the aggregate quit question shows.
    pub fn quit_document_names(&self) -> Vec<String> {
        self.editor.quit.names.clone()
    }

    /// Drops every draft belonging to `docs`, for this window's views.
    ///
    /// `all_views` is true at quit, where every window is closing. A window
    /// close leaves a draft alone while another window still shows the
    /// document: the buffer, lease and draft belong to that view.
    fn discard_documents(&mut self, docs: &[DocumentId], all_views: bool) {
        let window = self.id();
        for doc in docs {
            let Some(document) = self.shared.docs().get(*doc) else { continue };
            let last = self.is_last_view(&document);
            if (all_views || last)
                && let Some(key) = draft_key(&document)
            {
                self.shared.queue_store(StorePatch::RemoveDraft(key));
            }
            for tab in self.tabs.iter_mut().filter(|tab| tab.document_id() == Some(*doc)) {
                let tab_id = tab.id;
                document.release_edit(EditLease { window, tab: tab_id });
                tab.view.dirty = false;
                tab.view.draft_written = false;
                tab.view.draft_pending = false;
                tab.view.draft_due = None;
            }
        }
    }

    /// Writes the active tab's draft now (tab switch, close, quit).
    pub(crate) fn flush_active_draft(&mut self) {
        let shared = self.shared.clone();
        let Some(tab) = self.active_tab_mut() else { return };
        flush_tab_draft(shared.as_ref(), tab);
    }

    /// Writes every dirty editor tab's draft (window close, app quit).
    pub(crate) fn flush_all_drafts(&mut self) {
        let shared = self.shared.clone();
        for tab in &mut self.tabs {
            flush_tab_draft(shared.as_ref(), tab);
        }
    }

    /// The dictionary chosen for this launch, for the settings row (E-SPELL).
    pub fn spell_availability(&self) -> Option<Availability> {
        self.shared.spell_availability()
    }

    /// The viewport window to highlight, widened to the block that owns its
    /// first byte (OI-059).
    ///
    /// A large source is lexed one window at a time. A window cut inside a
    /// fenced block would start after that fence's opener, so the lexer would
    /// lose the language and paint the body as plain text. Blocks are already
    /// fence-aware ([`lmdv_edit::block_ranges`] keeps blank lines inside a
    /// fence), so owning block's range gives the lexer the opener and the
    /// closing fence it needs. A small source is highlighted whole; above the
    /// lexer's cap a caller without a window gets the caret's own window.
    fn syntax_window(text: &str, visible: Range<usize>) -> Range<usize> {
        let at = visible.start.min(text.len());
        let blocks = lmdv_edit::block_ranges(text);
        let index = blocks.partition_point(|block| block.end <= at);
        let Some(block) = blocks.get(index) else { return visible };
        block.start.min(visible.start)..block.end.max(visible.end).min(text.len())
    }

    /// The single field's syntax spans with spelling underlines composed in.
    ///
    /// The syntax spans keep their cache; spelling is painted on top, never
    /// cached with them, so a 300 ms answer never invalidates a highlight.
    pub(crate) fn editor_spans(
        &self,
        tab: &Tab,
        edit: &TextEdit,
        theme: &SyntaxTheme,
        visible: Option<Range<usize>>,
        underline: rune::Color,
    ) -> Vec<Span> {
        let window = match visible {
            Some(range) => Some(Self::syntax_window(&edit.text, range)),
            None if edit.text.len() > lmdv_edit::syntax::SYNTAX_MAX_BYTES => {
                // E-05: a large single field colours the caret's neighbourhood
                // instead of dropping highlighting altogether.
                let (from, to) = edit.range();
                let half = lmdv_edit::syntax::SYNTAX_MAX_BYTES / 2;
                let fence = Self::syntax_window(&edit.text, from..from);
                let context = from.saturating_sub(half)..to.saturating_add(half).min(edit.text.len());
                Some(fence.start.min(context.start)..fence.end.max(context.end).min(edit.text.len()))
            }
            None => None,
        };
        let spans = lmdv_edit::syntax::syntax_spans(edit, theme, window);
        let revision = tab.view.editor.as_ref().map(EditorSession::revision).unwrap_or(0);
        let ranges = self.spell_ranges(tab.id, revision);
        if ranges.is_empty() {
            return spans;
        }
        compose_underlines(spans, ranges, underline)
    }

    /// One block field's syntax spans with spelling underlines composed in.
    ///
    /// `block` is the block's whole-source range; only a check that covered it
    /// contributes, and the painted ranges are block-local.
    pub(crate) fn editor_block_spans(
        &self,
        edit: &TextEdit,
        theme: &SyntaxTheme,
        block: Range<usize>,
        underline: rune::Color,
    ) -> Vec<Span> {
        let spans = lmdv_edit::syntax::syntax_spans(edit, theme, None);
        let Some((tab, revision)) =
            self.active_tab().and_then(|tab| tab.view.editor.as_ref().map(|editor| (tab.id, editor.revision())))
        else {
            return spans;
        };
        let ranges = self.spell_block_ranges(tab, revision, block);
        if ranges.is_empty() {
            return spans;
        }
        compose_underlines(spans, &ranges, underline)
    }

    /// The plain text and source bytes of a preview block, for the block
    /// context menu's rich copy (OI-096).
    ///
    /// `BlockRef` carries the rendered text and the block's source lines, not
    /// byte offsets. Mapping the lines through the shared buffer gives the
    /// `SelectionCopy` the export worker expects, so the copied HTML describes
    /// the block the menu was opened on even while an edit is unsaved.
    // OI-096: the menu item that calls this lives in orchestrator-owned
    // `view.rs`; keep the helper built until it is wired there.
    pub(crate) fn block_selection_copy(&self, block: &lmdv_render::BlockRef) -> Option<(String, Range<usize>)> {
        let document = self.active_tab()?.document()?;
        let text = document.text();
        let last_line = text.line_count().saturating_sub(1);
        let start = text.line_start(block.line.min(last_line));
        let end = if block.end_line > last_line { text.text().len() } else { text.line_start(block.end_line) };
        (start <= end && !block.text.is_empty()).then(|| (block.text.clone(), start..end))
    }

    fn spell_ranges(&self, tab: TabId, revision: u64) -> &[Range<usize>] {
        if !self.shared.prefs().editor.spellcheck {
            return &[];
        }
        self.editor
            .spell
            .check_for(tab)
            .filter(|check| check.whole && check.revision == revision)
            .map_or(&[], |check| check.ranges.as_slice())
    }

    fn spell_block_ranges(&self, tab: TabId, revision: u64, block: Range<usize>) -> Vec<Range<usize>> {
        if !self.shared.prefs().editor.spellcheck {
            return Vec::new();
        }
        let Some(check) = self.editor.spell.check_for(tab) else { return Vec::new() };
        if check.revision != revision || check.window.start > block.start || check.window.end < block.end {
            return Vec::new();
        }
        check
            .ranges
            .iter()
            .filter(|range| range.start >= block.start && range.end <= block.end)
            .map(|range| range.start - block.start..range.end - block.start)
            .collect()
    }

    /// Starts importing a chosen `.dic`/`.aff` pair into the app's data
    /// folder on a worker. The completion lands in the spell mailbox, where
    /// success resets discovery so the new dictionary is loaded live.
    pub(crate) fn start_spell_dictionary_import(&mut self, dic_path: PathBuf) {
        let mailbox = self.spell_mailbox();
        let app_data = self.shared.dirs().data.clone();
        self.shared.jobs().import_spelling(mailbox, app_data, dic_path);
    }

    /// Test seam: queues one spelling completion on this window's spell mailbox.
    #[cfg(test)]
    pub(crate) fn post_spell_completion_for_test(&mut self, message: SpellMsg) {
        self.spell_mailbox().post(message);
    }

    /// Forgets the shared dictionary and this window's spelling cache so the
    /// next poll discovers and loads the imported pair promptly.
    fn reset_spell_after_import(&mut self) {
        let generation = self.shared.reset_spell();
        self.editor.spell.reset();
        self.editor.spell.generation = generation;
    }

    /// The spellchecker's own worker mailbox, woken like the window's.
    fn spell_mailbox(&mut self) -> Arc<SpellMailbox> {
        let waker = self.window_waker();
        if let Some(mailbox) = &self.editor.spell.mailbox {
            mailbox.attach(waker);
            return Arc::clone(mailbox);
        }
        let mailbox = Arc::new(SpellMailbox::new());
        mailbox.attach(waker);
        self.editor.spell.mailbox = Some(Arc::clone(&mailbox));
        mailbox
    }

    /// Whether spelling can show: the active tab is editing, or the settings
    /// dialog (which owns the toggle) is open.
    ///
    /// Discovery starts on the first poll, but its answer only counts as a
    /// frame change while one of these is true; in a reader-only window the
    /// process-wide scan finishes without asking the shell for another frame.
    fn spell_ui_visible(&self) -> bool {
        self.settings_is_open() || self.active_tab().is_some_and(|tab| tab.view.mode == Mode::Editor)
    }

    /// Discovery, loading and every check run on workers (ADR-008); the frame
    /// only arranges the 300 ms debounce and copies the answer's ranges.
    fn poll_spell(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        let generation = self.shared.spell_generation();
        if self.editor.spell.generation != generation {
            // Another window imported a dictionary: drop this window's
            // ranges and stale in-flight answer before draining the mailbox.
            self.editor.spell.reset();
            self.editor.spell.generation = generation;
            changed = true;
        }
        changed |= self.drain_spell();
        // One scan per process until a dictionary import resets discovery;
        // the dictionary follows the launch's UI locale (E-32).
        if self.shared.spell_discovery() == SpellDiscovery::Unknown
            && let Some(generation) = self.shared.begin_spell_discovery()
        {
            let mailbox = self.spell_mailbox();
            let roots = lmdv_edit::spell::dictionary_roots(Some(&self.shared.dirs().data));
            let tags = lmdv_edit::spell::requested_tags(self.shared.prefs().locale.as_deref());
            self.shared.jobs().discover_spelling(mailbox, generation, roots, tags);
        }
        let enabled = self.shared.prefs().editor.spellcheck;
        if enabled
            && self.shared.spell_dictionary().is_none()
            && let Some(files) = self.shared.spell_availability().map(|found| found.files)
            && let Some(generation) = self.shared.begin_spell_load()
        {
            let mailbox = self.spell_mailbox();
            self.shared.jobs().load_spelling(mailbox, generation, files);
        }
        let Some((tab, revision, window, text, whole)) = self.spell_target() else {
            self.editor.spell.due = None;
            return changed;
        };
        let Some(dictionary) = self.shared.spell_dictionary() else {
            self.editor.spell.due = None;
            return changed;
        };
        if !enabled || window.is_empty() {
            self.editor.spell.due = None;
            return changed;
        }
        let satisfied =
            self.editor.spell.check_for(tab).is_some_and(|check| check.revision == revision && check.window == window);
        if satisfied {
            self.editor.spell.due = None;
            return changed;
        }
        let edited = self.editor.spell.seen != Some((tab, revision));
        if edited {
            // A trailing debounce: the last keystroke pushes the check out.
            self.editor.spell.seen = Some((tab, revision));
            self.editor.spell.due = Some(now + SPELL_DEBOUNCE);
            tx.wake_at(now + SPELL_DEBOUNCE);
        } else if self.editor.spell.due.is_none() {
            // Scrolling in block mode changed the visible rows; check them
            // without waiting for the next keystroke.
            self.editor.spell.due = Some(now);
        }
        if !self.editor.spell.due.is_some_and(|due| now >= due) || self.editor.spell.in_flight.is_some() {
            return changed;
        }
        let mailbox = self.spell_mailbox();
        let job = self.shared.jobs().check_spelling(mailbox, tab, revision, dictionary, window, text, whole);
        self.editor.spell.in_flight = Some(job);
        self.editor.spell.in_flight_tab = Some(tab);
        self.editor.spell.due = None;
        changed
    }

    /// Applies the workers' answers. A stale generation, revision or tab is
    /// dropped; only the current editor's ranges reach the view.
    fn drain_spell(&mut self) -> bool {
        let Some(mailbox) = self.editor.spell.mailbox.clone() else { return false };
        let mut changed = false;
        for message in mailbox.drain() {
            match message {
                SpellMsg::Discovered { generation, found } => {
                    let applied = self.shared.finish_spell_discovery(generation, found);
                    changed |= applied && self.spell_ui_visible();
                }
                SpellMsg::Loaded { generation, result } => {
                    let applied = self.shared.finish_spell_load(generation, result.ok());
                    changed |= applied && self.spell_ui_visible();
                }
                SpellMsg::Checked { job, tab, revision, window, whole, ranges } => {
                    if self.editor.spell.in_flight != Some(job) {
                        continue;
                    }
                    self.editor.spell.in_flight = None;
                    self.editor.spell.in_flight_tab = None;
                    let current = self
                        .active_tab()
                        .and_then(|tab| tab.view.editor.as_ref().map(|editor| (tab.id, editor.revision())));
                    if current == Some((tab, revision)) {
                        self.editor.spell.checks.insert(tab, SpellCheck { revision, window, whole, ranges });
                        changed = true;
                    }
                }
                SpellMsg::DictionaryImported { result } => match result {
                    Ok(imported) => {
                        self.notice_kind(
                            lmdv_i18n::t!("msg.spellDictionaryImported", "name" => imported.language),
                            NoticeKind::Success,
                        );
                        self.reset_spell_after_import();
                        changed = true;
                    }
                    Err(error) => {
                        self.notice_kind(lmdv_i18n::t!("msg.spellDictionaryFailed", "err" => error), NoticeKind::Error);
                        changed = true;
                    }
                },
            }
        }
        changed
    }

    /// The active editor's tab, revision, checked window and text.
    ///
    /// The single field checks the whole buffer. Block mode checks only the
    /// rows the source is showing (its first screenful until the view reports
    /// them), so a 1 MiB document is never walked for one keystroke.
    fn spell_target(&self) -> Option<(TabId, u64, Range<usize>, String, bool)> {
        let tab = self.active_tab()?;
        if tab.view.mode != Mode::Editor {
            return None;
        }
        let editor = tab.view.editor.as_ref()?;
        let text = editor.text();
        let block_mode = editor.block_mode_active();
        let window = if block_mode {
            let blocks = lmdv_edit::block_ranges(text);
            let visible = self.editor.visible_blocks.clone().unwrap_or_else(|| {
                let end = blocks.len().min(SPELL_BLOCK_FALLBACK);
                0..end
            });
            let start = visible.start.min(blocks.len().saturating_sub(1));
            let end = visible.end.max(start + 1).min(blocks.len());
            blocks.get(start)?.start..blocks.get(end.saturating_sub(1))?.end
        } else {
            0..text.len()
        };
        let checked = text.get(window.clone())?.to_owned();
        Some((tab.id, editor.revision(), window, checked, !block_mode))
    }

    /// Fills the preview debounce and draft timers, and consumes watcher events.
    pub(crate) fn poll_editor(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = self.poll_save_as_probes();
        changed |= self.poll_spell(now, tx);
        if let Some(until) = self.editor.saved_flash_until {
            if now >= until {
                self.editor.saved_flash_until = None;
                self.editor.saved_flash_armed = false;
                changed = true;
            } else if !self.editor.saved_flash_armed {
                self.editor.saved_flash_armed = true;
                tx.wake_at(until);
            }
        }
        // Preview and draft debounce for the active editor.
        let (preview_pending, preview_due, draft_pending, draft_due) = match self.active_tab() {
            Some(tab) if tab.view.mode == Mode::Editor => {
                (tab.view.preview_pending, tab.view.preview_due, tab.view.draft_pending, tab.view.draft_due)
            }
            _ => (false, None, false, None),
        };
        // E-05: a failed parse keeps the last good article on screen and asks
        // once for attention through the dismissible notice bar.
        changed |= self.poll_preview_error();
        if preview_pending && preview_due.is_none() {
            if let Some(tab) = self.active_tab_mut() {
                tab.view.preview_due = Some(now + PREVIEW_DEBOUNCE);
            }
            tx.wake_at(now + PREVIEW_DEBOUNCE);
            changed = true;
        }
        if preview_pending && preview_due.is_some_and(|due| now >= due) {
            if let Some(tab) = self.active_tab_mut() {
                tab.view.preview_pending = false;
            }
            changed = true;
        }
        if draft_pending && draft_due.is_none() {
            if let Some(tab) = self.active_tab_mut() {
                tab.view.draft_due = Some(now + DRAFT_DEBOUNCE);
            }
            tx.wake_at(now + DRAFT_DEBOUNCE);
            changed = true;
        }
        if draft_pending && draft_due.is_some_and(|due| now >= due) {
            self.flush_active_draft();
            if let Some(tab) = self.active_tab_mut() {
                tab.view.draft_pending = false;
                tab.view.draft_due = None;
            }
            changed = true;
        }
        changed |= self.poll_file_events(now, tx);
        // E-07: one-way editor→preview sync. It only reacts to a changed
        // source offset, a moved caret or a parse completion; manual preview
        // scrolling never reaches it.
        self.poll_scroll_sync(now, tx);
        changed
    }

    /// E-05: announces a failed preview parse once, keeping the last good
    /// article on screen.
    ///
    /// [`crate::window::TabView::reader_error`] is the failure the parse
    /// completion recorded; a later good parse clears it. Only a tab that
    /// already has a preview shows the notice — a first parse that fails has
    /// nothing to keep, and the viewer's source preview carries the reason.
    fn poll_preview_error(&mut self) -> bool {
        let failure = self.active_tab().and_then(|tab| {
            if tab.view.mode != Mode::Editor {
                return None;
            }
            let reason = tab.view.reader_error.as_ref()?;
            Some((tab.id, reason.clone(), tab.view.reader.is_some()))
        });
        let Some((tab_id, reason, has_preview)) = failure else {
            self.editor.preview_error = None;
            return false;
        };
        if !has_preview || self.editor.preview_error.as_ref().is_some_and(|(id, seen)| *id == tab_id && *seen == reason)
        {
            return false;
        }
        let message = lmdv_i18n::t!("msg.previewError", "err" => reason.clone());
        self.editor.preview_error = Some((tab_id, reason));
        self.notice(message);
        true
    }

    /// Applies watcher events since this window last looked.
    fn poll_file_events(&mut self, _now: f64, _tx: &mut Tx) -> bool {
        let events = self.shared.file_events_since(self.editor.watch_seq);
        let mut changed = false;
        for (seq, event) in events {
            self.editor.watch_seq = self.editor.watch_seq.max(seq);
            changed |= self.apply_file_event(event);
        }
        changed
    }

    /// One watcher decision (also the test seam).
    pub(crate) fn apply_file_event(&mut self, event: lmdv_io::watch::FileEvent) -> bool {
        use lmdv_io::watch::FileEvent;
        match event {
            FileEvent::Changed { path } => self.on_file_changed(&path),
            FileEvent::Renamed { from, to } => self.on_file_renamed(&from, &to),
            FileEvent::Removed { path } => self.on_file_removed(&path),
            // OI-178: window-level, not a document. The watcher already
            // re-probed every followed document, and its Changed/Removed
            // events follow this one, so one notice + a watch reinstall.
            FileEvent::Overflow => {
                self.shared.sync_watch_files();
                self.notice(lmdv_i18n::t!("msg.watchOverflow"));
                true
            }
        }
    }

    fn docs_for_path(&self, path: &Path) -> Vec<DocumentId> {
        let mut docs = Vec::new();
        for tab in &self.tabs {
            if let Some(doc) = tab.document()
                && doc.key.borrow().path() == Some(path)
                && !docs.contains(&doc.id)
            {
                docs.push(doc.id);
            }
        }
        docs
    }

    fn on_file_changed(&mut self, path: &Path) -> bool {
        let docs = self.docs_for_path(path);
        if docs.is_empty() {
            return false;
        }
        let mut changed = false;
        for doc_id in docs {
            let Some(document) = self.shared.docs().get(doc_id) else { continue };
            if document.ignore_writes_until.get().is_some_and(|until| Instant::now() < until) {
                continue;
            }
            let dirty =
                document.is_dirty() || self.tabs.iter().any(|tab| tab.document_id() == Some(doc_id) && tab.view.dirty);
            if dirty {
                for tab in self.tabs.iter_mut().filter(|tab| tab.document_id() == Some(doc_id)) {
                    tab.view.disk_changed = true;
                }
                if self.editor.prompt.is_none() {
                    self.flush_all_drafts();
                    self.editor.prompt = Some(Prompt::DiskChanged { doc: doc_id });
                }
                changed = true;
            } else if !self.editor.after_save.contains_key(&doc_id) {
                // R-21: only different text reloads; an mtime-only touch is
                // compared on the read's return and updates the baseline then.
                self.start_reload(doc_id, path.to_path_buf(), ReloadIntent::Compare);
                changed = true;
            }
        }
        changed
    }

    fn on_file_renamed(&mut self, from: &Path, to: &Path) -> bool {
        let docs = self.docs_for_path(from);
        if docs.is_empty() {
            return false;
        }
        for doc_id in docs {
            let Some(document) = self.shared.docs().get(doc_id) else { continue };
            let old_key = draft_key(&document);
            let (meta, hash) = {
                let saved = document.saved.borrow();
                (saved.meta, saved.hash)
            };
            document.set_saved(meta, hash, to.to_path_buf());
            *document.title.borrow_mut() = title_for_path(to);
            self.shared.docs_mut().rekey(doc_id, DocumentKey::File(to.to_path_buf()));
            self.shared.watch_path(to);
            self.shared.unwatch_path(from);
            self.shared.rename_position(from, to);
            self.shared.rename_recent(from, to);
            self.rename_bookmarks(from, to);
            self.rename_history_paths(from, to);
            if let Some(key) = old_key {
                self.shared.queue_store(StorePatch::RemoveDraft(key));
            }
            for tab in self.tabs.iter_mut().filter(|tab| tab.document_id() == Some(doc_id)) {
                tab.refresh_title();
            }
        }
        // R-23: name the file the manager action moved it to. The document,
        // its places and its drafts already followed above; this is the one
        // user-visible sentence.
        self.notice(lmdv_i18n::t!("msg.renamedTo", "name" => title_for_path(to)));
        self.flush_all_drafts();
        self.sync_editor_titles();
        true
    }

    fn on_file_removed(&mut self, path: &Path) -> bool {
        let docs = self.docs_for_path(path);
        if docs.is_empty() {
            return false;
        }
        for doc_id in docs {
            let Some(document) = self.shared.docs().get(doc_id) else { continue };
            if document.ignore_writes_until.get().is_some_and(|until| Instant::now() < until) {
                continue;
            }
            document.mark_gone();
            if self.editor.prompt.is_none() {
                self.editor.prompt = Some(Prompt::FileDeleted { doc: doc_id, after: AfterSave::Dismiss });
            }
            // OI-217: prune the deleted document's `assets/` folder through a
            // job (no `std::fs` in handlers/views). A missing folder or sidecar
            // is a no-op and nothing outside `assets/` is touched.
            self.shared.jobs().cleanup_assets(self.worker().clone(), path.to_path_buf());
        }
        true
    }

    /// Reloads a clean document from disk, keeping the reading anchor.
    pub(crate) fn reload_document(&mut self, doc: DocumentId, path: PathBuf) {
        let document = self.shared.docs().get(doc);
        if let Some(document) = document
            && document.is_dirty()
        {
            if self.editor.prompt.is_none() {
                self.flush_all_drafts();
                self.editor.prompt = Some(Prompt::DiskChanged { doc });
            }
            return;
        }
        self.start_reload(doc, path, ReloadIntent::Replace);
    }

    /// Starts the load and queues the anchor restore; no dirty check.
    fn start_reload(&mut self, doc: DocumentId, path: PathBuf, intent: ReloadIntent) {
        let compare = intent == ReloadIntent::Compare;
        if compare {
            self.editor.compare_reloads.insert(doc);
        } else {
            self.editor.compare_reloads.remove(&doc);
        }
        if intent == ReloadIntent::ReopenCheck {
            self.editor.reopen_checks.insert(doc);
        } else {
            self.editor.reopen_checks.remove(&doc);
        }
        let anchor = self
            .tabs
            .iter()
            .find(|tab| tab.document_id() == Some(doc))
            .map(|tab| tab.view.anchor.clone())
            .unwrap_or_default();
        // A watcher read is only restored once it proves to hold different
        // text; a `touch` must not move the page (R-21). A reopen check does
        // the same, so the anchor is queued by its completion when the text
        // really changed (E-15).
        if !compare && intent != ReloadIntent::ReopenCheck && self.active_document_id() == Some(doc) {
            self.begin_restore(&anchor);
        }
        self.start_load(doc, path);
        // Reloads keep the old article (and the editor field) visible while
        // the new text is read; only a first load shows the loading card.
        if let Some(document) = self.shared.docs().get(doc) {
            *document.status.borrow_mut() = DocStatus::Ready;
        }
    }

    /// E-15: a same-file reopen checks the disk.
    ///
    /// The answer travels the ordinary reload path with [`ReloadIntent::ReopenCheck`]:
    /// identical text only refreshes the saved metadata, different text reloads
    /// a clean view with its reading anchor restored, and a dirty buffer is
    /// never read over — its tabs are marked changed and the existing
    /// file-changed question asks, exactly as the watcher does (R-22).
    pub(crate) fn check_open_document(&mut self, doc: DocumentId) {
        let Some(document) = self.shared.docs().get(doc) else { return };
        // A loading, deleted or failed document has no baseline to compare.
        if !matches!(*document.status.borrow(), DocStatus::Ready) {
            return;
        }
        let Some(path) = document.key.borrow().path().map(Path::to_path_buf) else { return };
        self.start_reload(doc, path, ReloadIntent::ReopenCheck);
    }

    /// Reloads after the user chose Reload for a dirty buffer: the draft is
    /// dropped and the buffer is replaced by the file (E-10/E-15).
    pub(crate) fn force_reload(&mut self, doc: DocumentId, path: PathBuf) {
        if let Some(document) = self.shared.docs().get(doc)
            && let Some(key) = draft_key(&document)
        {
            self.shared.queue_store(StorePatch::RemoveDraft(key));
        }
        for tab in self.tabs.iter_mut().filter(|tab| tab.document_id() == Some(doc)) {
            tab.view.draft_written = false;
            tab.view.draft_pending = false;
            tab.view.disk_changed = false;
        }
        self.start_reload(doc, path, ReloadIntent::Replace);
    }

    /// `Ctrl+R`/F5: reload the active file document (R-20).
    ///
    /// In edit mode a dirty buffer is left alone (the watcher's warning, R-22,
    /// is the only path that asks); pasted text has no file and does nothing.
    pub(crate) fn request_reload(&mut self, _tx: &mut Tx) {
        let Some(doc) = self.active_document_id() else { return };
        let Some(document) = self.shared.docs().get(doc) else { return };
        let Some(path) = document.key.borrow().path().map(Path::to_path_buf) else { return };
        if document.is_dirty() || self.tabs.iter().any(|tab| tab.document_id() == Some(doc) && tab.view.dirty) {
            return;
        }
        self.reload_document(doc, path);
    }

    /// Asks the worker whether a draft exists for a file document (E-17).
    pub(crate) fn request_draft_check(&mut self, doc: DocumentId) {
        if self.shared.is_headless() {
            return;
        }
        let Some(document) = self.shared.docs().get(doc) else { return };
        let Some(key) = draft_key(&document) else { return };
        if !self.shared.mark_draft_checked(doc) {
            return;
        }
        self.shared.jobs().load_draft(self.worker().clone(), doc, key, self.shared.dirs().clone());
    }

    /// Handles a draft read: identical drafts vanish, differing ones are offered.
    pub(crate) fn handle_draft_loaded(
        &mut self,
        doc: DocumentId,
        key: String,
        draft: Option<Draft>,
        issue: Option<lmdv_io::store::DraftIssue>,
    ) -> bool {
        // A newer version's or another app's draft stays on disk (OI-169).
        if let Some(issue) = issue {
            self.shared.protect_drafts(std::slice::from_ref(&issue));
        }
        let Some(draft) = draft else { return false };
        let Some(document) = self.shared.docs().get(doc) else { return false };
        if self.tabs.iter().any(|tab| tab.document_id() == Some(doc) && tab.view.editor.is_some()) {
            return false;
        }
        // E-17: another window holding the edit lease owns the buffer; its
        // draft (if any) belongs to that editing session, not to a restore
        // offer here. The shared lease is the cross-window check the original
        // needed a BroadcastChannel for.
        if document.lease_holder().is_some() {
            return false;
        }
        let disk = document.text().text().to_owned();
        if draft.text == disk {
            self.shared.queue_store(StorePatch::RemoveDraft(key));
            return false;
        }
        if self.editor.prompt.is_some() {
            return false;
        }
        self.editor.prompt = Some(Prompt::Draft { doc, key, draft });
        true
    }

    /// Restores a draft into edit mode without touching the file (E-18).
    fn restore_draft(&mut self, doc: DocumentId, key: String, draft: Draft, tx: &mut Tx) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.document_id() == Some(doc)) {
            self.switch_to_index(index);
        }
        if !self.enter_editor(Some(draft.text), tx) {
            self.editor.prompt = None;
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.view.draft_pending = true;
            tab.view.draft_due = None;
            tab.view.draft_written = true;
        }
        // The draft stays as a backup until the next save or a discard.
        let _ = key;
        self.editor.prompt = None;
    }

    /// The tab-close guard: only the last view of a dirty document asks
    /// (E-13/T-05). Another window's view keeps the buffer and its draft.
    pub(crate) fn guard_close_tab(&mut self, id: TabId) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else { return false };
        if self.editor.quit.saving {
            // The aggregate quit is already saving; its tabs stay until it ends.
            return true;
        }
        let Some(document) = self.tabs[index].document().cloned() else { return false };
        if !document.is_dirty() {
            return false;
        }
        // Another window still shows it: this view may close silently.
        if !self.is_last_view(&document) {
            return false;
        }
        self.flush_active_draft();
        self.editor.prompt = Some(Prompt::CloseTab { tab: id, doc: document.id });
        self.sync_registry();
        true
    }

    /// Quits the application after one aggregate question for every window.
    ///
    /// Dirty and pasted documents from all windows are named in this window's
    /// dialog, deduplicated by document, and saved in turn. A question already
    /// open elsewhere is never duplicated: it is brought forward instead.
    pub(crate) fn request_quit(&mut self) {
        if self.editor.prompt.is_some() || self.editor.quit.saving {
            return;
        }
        if let Some(other) = self.shared.window_with_prompt(Some(self.id())) {
            self.shared.focus_window(other);
            self.notice(lmdv_i18n::t!("msg.otherWindowAsking"));
            return;
        }
        let docs = self.quit_documents();
        if docs.is_empty() {
            self.shared.set_quitting();
            self.ui.quit_requested = true;
            return;
        }
        self.flush_all_drafts();
        // T-25: while the quit question is open, launches route elsewhere.
        self.arm_quit_prompt(docs);
    }

    /// Every document a quit must name: the registry's union across windows
    /// plus this window's own tabs, so a tab opened or edited in the current
    /// frame is never missed.
    fn quit_documents(&self) -> Vec<CloseDoc> {
        let mut docs = self.shared.close_documents();
        for tab in &self.tabs {
            let Some(document) = tab.document() else { continue };
            if docs.iter().any(|doc| doc.id == document.id) {
                continue;
            }
            let pasted = matches!(*document.key.borrow(), DocumentKey::Untitled(_));
            let dirty = document.is_dirty();
            if pasted || dirty {
                docs.push(CloseDoc { id: document.id, title: close_title(document), pasted, dirty });
            }
        }
        docs.sort_by_key(|doc| doc.id);
        docs
    }

    /// Issues the close the prompt resolved to.
    fn issue_close(&mut self) {
        self.shared.set_window_closing(self.id(), true);
        self.ui.close_requested = true;
    }

    /// The window-close guard: only documents this window would take with it
    /// are named, in one dialog (T-24).
    pub(crate) fn guard_close_window(&mut self) -> bool {
        if self.editor.prompt.is_some() || self.editor.quit.saving {
            // T-25: one question at a time; a second close changes nothing.
            // A quit already saving is this window's close.
            return true;
        }
        if self.close_documents().is_empty() {
            return false;
        }
        self.flush_all_drafts();
        // T-25: while the close question is open, launches route elsewhere.
        self.shared.set_window_closing(self.id(), true);
        self.editor.prompt = Some(Prompt::CloseWindow);
        self.sync_registry();
        true
    }

    /// Every document this window's close question names, for the dialog.
    pub fn dirty_document_names(&self) -> Vec<String> {
        self.close_documents().into_iter().filter(|doc| doc.dirty).map(|doc| doc.title).collect()
    }

    /// The active save's checked flash, if any.
    pub fn saved_flash(&self) -> bool {
        self.editor.saved_flash_until.is_some()
    }

    /// The open decision, when there is one.
    pub fn prompt(&self) -> Option<&Prompt> {
        self.editor.prompt.as_ref()
    }

    /// The primary dialog action: Save / Overwrite / Reload / Restore / Save
    /// again / Save all.
    pub(crate) fn prompt_primary(&mut self, tx: &mut Tx) {
        let Some(prompt) = self.editor.prompt.clone() else { return };
        match prompt {
            Prompt::DiscardEdit { doc } => {
                self.editor.prompt = None;
                self.request_save(doc, AfterSave::LeaveEditor, tx);
            }
            Prompt::CloseTab { tab, doc } => {
                self.editor.prompt = None;
                self.request_save(doc, AfterSave::CloseTab(tab), tx);
            }
            Prompt::CloseWindow => {
                self.editor.prompt = None;
                self.editor.close_on_clean = true;
                // Pasted text has no file: Save all asks for a path even when
                // it was never edited (T-24).
                let docs: Vec<DocumentId> = self.close_documents().into_iter().map(|doc| doc.id).collect();
                if docs.is_empty() {
                    self.issue_close();
                    return;
                }
                for doc in docs {
                    self.editor.close_pending.insert(doc);
                    if let Some(after) = self.editor.after_save.get_mut(&doc) {
                        // A save already in flight is this document's save.
                        *after = AfterSave::CloseWindow;
                    } else {
                        self.request_save(doc, AfterSave::CloseWindow, tx);
                    }
                }
            }
            Prompt::Quit => {
                self.editor.prompt = None;
                let queue: VecDeque<DocumentId> = self.editor.quit.docs.iter().copied().collect();
                self.editor.quit.queue = queue;
                self.editor.quit.saving = true;
                self.save_next_quit_document(tx);
            }
            Prompt::SaveConflict { doc, after } => {
                self.editor.prompt = None;
                let path = self
                    .shared
                    .docs()
                    .get(doc)
                    .and_then(|document| document.key.borrow().path().map(Path::to_path_buf));
                if let Some(path) = path {
                    self.start_save(doc, path, None, false, after);
                }
            }
            Prompt::TaskConflict { edit } => {
                self.editor.prompt = None;
                self.resolve_task_conflict(edit);
            }
            Prompt::FileDeleted { doc, after } => {
                self.editor.prompt = None;
                let path = self
                    .shared
                    .docs()
                    .get(doc)
                    .and_then(|document| document.key.borrow().path().map(Path::to_path_buf));
                if let Some(path) = path {
                    self.start_save(doc, path, None, true, after);
                }
            }
            Prompt::DiskChanged { doc } => {
                self.editor.prompt = None;
                let path = self
                    .shared
                    .docs()
                    .get(doc)
                    .and_then(|document| document.key.borrow().path().map(Path::to_path_buf));
                if let Some(path) = path {
                    self.force_reload(doc, path);
                }
            }
            Prompt::Draft { doc, key, draft } => self.restore_draft(doc, key, draft, tx),
            Prompt::LeaseHeld { .. } => {
                self.editor.prompt = None;
            }
            Prompt::OpenExternal { path } => {
                self.editor.prompt = None;
                // L-07/OI-051: the desktop handler runs on a worker only after
                // the user pressed Open in the modal. A test sink receives the
                // path instead of a process spawn.
                self.shared.open_external(self.worker().clone(), path);
            }
            Prompt::UpdateAvailable { url, .. } => {
                self.editor.prompt = None;
                // ADR-029: the release page opens only on this explicit press,
                // through the same host URL path as the Help links. There is no
                // download, install or restart and no second network call.
                if let Err(error) = tx.open_url(&url) {
                    self.notice(lmdv_i18n::t!("msg.openFailed", "name" => url, "err" => error));
                }
            }
        }
    }

    /// The secondary action: Don’t save / Keep theirs / Keep mine / Discard.
    pub(crate) fn prompt_secondary(&mut self, _tx: &mut Tx) {
        let Some(prompt) = self.editor.prompt.clone() else { return };
        match prompt {
            Prompt::DiscardEdit { .. } => {
                self.prompt_discard_edit(&mut Tx::default());
            }
            Prompt::CloseTab { tab, .. } => {
                self.editor.prompt = None;
                self.discard_and_close_tab(tab);
            }
            Prompt::CloseWindow => {
                self.editor.prompt = None;
                self.editor.close_on_clean = false;
                self.editor.close_pending.clear();
                let docs: Vec<DocumentId> = self.close_documents().into_iter().map(|doc| doc.id).collect();
                self.discard_documents(&docs, false);
                self.issue_close();
            }
            Prompt::Quit => {
                self.editor.prompt = None;
                let docs: Vec<DocumentId> = std::mem::take(&mut self.editor.quit.docs);
                self.discard_documents(&docs, true);
                self.editor.quit.clear();
                self.shared.set_quitting();
                self.ui.quit_requested = true;
            }
            Prompt::SaveConflict { .. } => {
                self.editor.prompt = None;
                self.abandon_close();
                self.notice(lmdv_i18n::t!("msg.keptDiskDirty"));
            }
            Prompt::TaskConflict { edit } => {
                self.editor.prompt = None;
                self.keep_task_theirs(edit);
            }
            Prompt::FileDeleted { .. } => {
                self.editor.prompt = None;
                self.abandon_close();
                self.notice(lmdv_i18n::t!("msg.keptDeletedBuffer"));
            }
            Prompt::DiskChanged { doc } => {
                self.editor.prompt = None;
                for tab in self.tabs.iter_mut().filter(|tab| tab.document_id() == Some(doc)) {
                    tab.view.disk_changed = false;
                }
            }
            Prompt::Draft { key, .. } => {
                self.shared.queue_store(StorePatch::RemoveDraft(key));
                self.editor.prompt = None;
            }
            Prompt::LeaseHeld { .. } => {
                self.editor.prompt = None;
            }
            Prompt::OpenExternal { path } => {
                // Same as Cancel: the user declined the hand-off, so leave
                // L-07's honest notice (with its own Open/reveal action).
                self.editor.prompt = None;
                self.non_markdown_notice(&path);
            }
            Prompt::UpdateAvailable { .. } => {
                // Declining the notice changes nothing: no page opens.
                self.editor.prompt = None;
            }
        }
    }

    /// Cancel: nothing changes. Dismissing a draft offer deletes the draft,
    /// as the original does (E-17). Cancelling OI-051's external-open prompt
    /// restores L-07's plain non-Markdown notice.
    pub(crate) fn prompt_cancel(&mut self) {
        let declined = match self.editor.prompt.take() {
            Some(Prompt::Draft { key, .. }) => {
                self.shared.queue_store(StorePatch::RemoveDraft(key));
                None
            }
            Some(Prompt::OpenExternal { path }) => Some(path),
            _ => None,
        };
        self.editor.prompt = None;
        // T-23: Cancel stops a close-others/right sequence.
        self.cancel_close_batch();
        self.editor.close_on_clean = false;
        self.editor.close_pending.clear();
        self.editor.quit.clear();
        // A cancelled close prompt makes this window a routing target again.
        self.shared.set_window_closing(self.id(), false);
        self.sync_registry();
        if let Some(path) = declined {
            self.non_markdown_notice(&path);
        }
    }

    /// Closes a tab without the dirty guard (after Save or Don't save).
    pub(crate) fn close_tab_unchecked(&mut self, tab: TabId) -> bool {
        let closed = self.close_tab(tab) == crate::window::CloseOutcome::Closed;
        if closed {
            self.sync_editor_panes();
        }
        closed
    }

    fn discard_and_close_tab(&mut self, tab: TabId) {
        let doc = self.tabs.iter().find(|candidate| candidate.id == tab).and_then(Tab::document).cloned();
        if let Some(document) = &doc {
            // Another window still shows the document: its buffer, lease and
            // draft stay exactly as they are.
            if self.is_last_view(document)
                && let Some(key) = draft_key(document)
            {
                self.shared.queue_store(StorePatch::RemoveDraft(key));
            }
            document.release_edit(EditLease { window: self.id(), tab });
        }
        if let Some(tab) = self.tabs.iter_mut().find(|candidate| candidate.id == tab) {
            tab.view.dirty = false;
            tab.view.draft_written = false;
            tab.view.draft_pending = false;
        }
        self.close_tab_unchecked(tab);
        let active = self.active_tab().and_then(Tab::document).cloned();
        if let Some(document) = active {
            self.sync_tab_dirty(&document);
        }
    }

    /// Updates every tab's cached dirty flag for `document`.
    pub(crate) fn sync_tab_dirty(&mut self, document: &Document) {
        let dirty = document.is_dirty();
        for tab in self.tabs.iter_mut().filter(|tab| tab.document_id() == Some(document.id)) {
            tab.view.dirty = dirty;
        }
    }

    /// Refreshes titles after a mode, buffered-name or dirty change.
    pub(crate) fn sync_editor_titles(&mut self) {
        for tab in &mut self.tabs {
            tab.refresh_title();
        }
    }

    /// Renames this window's Back/Forward places from one key to another.
    ///
    /// File places are keyed by path; pasted text's are keyed `pasted:<id>`, so
    /// a Save as passes that key rather than a path (E-11).
    fn rename_history_keys(&mut self, from: &str, to: &Path) {
        let to = to.to_string_lossy();
        for tab in &mut self.tabs {
            tab.view.nav.rename_path(from, &to);
        }
    }

    /// Tells the other windows that a Save as moved `doc` to a new path
    /// (OI-173), so their Back/Forward places and tab titles follow it.
    ///
    /// Positions and recents live on [`crate::shared::AppShared`] and were
    /// renamed once by the saving window; a watch is process-wide too.
    fn broadcast_document_rename(&self, doc: DocumentId, from: &Path, to: &Path) {
        self.broadcast_window_rename(doc, from, to);
    }

    /// The draft key of a document: its path, or `pasted:<id>` (E-16/E-39).
    pub fn draft_key_of(document: &Document) -> Option<String> {
        draft_key(document)
    }
}

/// Writes or removes one tab's draft according to its state.
///
/// A tab that reads clean never removes a draft while the shared document is
/// still dirty: another window may be showing that edit, and the draft is its
/// crash backup (P4-02a).
fn flush_tab_draft(shared: &crate::shared::AppShared, tab: &mut Tab) {
    let Some(document) = tab.document().cloned() else { return };
    let Some(editor) = tab.view.editor.as_mut() else { return };
    editor.flush_blocks();
    let Some(key) = draft_key(&document) else { return };
    // A quit already knows every document's fate (saved or discarded); a
    // second window's drop must not resurrect a discarded draft (T-24). It may
    // still clean up the draft of a document that is back at its saved text.
    if shared.is_quitting() {
        if tab.view.draft_written && !document.is_dirty() {
            shared.queue_store(StorePatch::RemoveDraft(key));
            tab.view.draft_written = false;
        }
        tab.view.draft_pending = false;
        return;
    }
    let dirty = tab.view.dirty && document.is_dirty();
    if !dirty {
        if tab.view.draft_written && !document.is_dirty() {
            shared.queue_store(StorePatch::RemoveDraft(key));
            tab.view.draft_written = false;
        }
        tab.view.draft_pending = false;
        return;
    }
    let base = tab.view.edit_base.clone().unwrap_or_default();
    let draft = Draft::new(editor.text().to_owned(), base, crate::shared::unix_millis());
    shared.queue_store(StorePatch::Draft { key, draft });
    tab.view.draft_written = true;
    tab.view.draft_pending = false;
}

/// The store key for a document.
pub fn draft_key(document: &Document) -> Option<String> {
    match &*document.key.borrow() {
        DocumentKey::File(path) => Some(draft_key_for_path(path)),
        DocumentKey::Untitled(paste) => Some(format!("pasted:{}", paste.0)),
        DocumentKey::Start => None,
    }
}

fn draft_key_for_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The common prefix/suffix difference between two texts, on char boundaries.
pub(crate) fn change_range(old: &str, new: &str) -> (usize, usize, usize) {
    let mut start = 0;
    let max = old.len().min(new.len());
    while start < max && old.as_bytes()[start] == new.as_bytes()[start] {
        start += 1;
    }
    while start > 0 && (!old.is_char_boundary(start) || !new.is_char_boundary(start)) {
        start -= 1;
    }
    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end > start && new_end > start && old.as_bytes()[old_end - 1] == new.as_bytes()[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }
    while (old_end < old.len() && !old.is_char_boundary(old_end))
        || (new_end < new.len() && !new.is_char_boundary(new_end))
    {
        old_end += 1;
        new_end += 1;
    }
    (start, old_end, new_end)
}

/// The folder a Save as starts in (E-11).
///
/// A file saves beside itself. Pasted text has no folder of its own: it starts
/// in the file browser's folder — the paste home — and in the user's Documents
/// folder while the pane has no folder yet.
pub fn save_as_folder_for(
    document_path: Option<&Path>,
    pane_root: Option<&Path>,
    documents: Option<&Path>,
) -> Option<PathBuf> {
    match document_path {
        Some(path) => path.parent().map(Path::to_path_buf),
        None => pane_root.or(documents).map(Path::to_path_buf),
    }
}

/// The Documents folder Save as falls back to for pasted text (E-11).
///
/// `lmdv-io` resolves the XDG roots but exposes no documents folder yet, so the
/// plain home spelling stands in; a `dirs::document_dir()` helper there would
/// follow a localized `user-dirs.dirs` instead (reported as an io follow-up).
fn documents_folder() -> Option<PathBuf> {
    lmdv_io::documents_dir()
}

/// A filesystem-safe default name for Save as (E-11).
pub fn suggested_file_name(title: &str) -> String {
    let trimmed = title.trim();
    let mut name: String = trimmed
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '-',
            ch if ch.is_control() => '-',
            ch => ch,
        })
        .collect();
    name = name.trim_matches(['.', ' ']).to_owned();
    if name.is_empty() {
        name = "Untitled".to_owned();
    }
    if !name.to_ascii_lowercase().ends_with(".md") {
        name.push_str(".md");
    }
    name
}

fn is_ready(document: &Document) -> bool {
    matches!(*document.status.borrow(), DocStatus::Ready)
}
