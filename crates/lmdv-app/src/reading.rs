//! Reading positions: capture, restore and the `--line` jump.
//!
//! A position is the nearest heading above the viewport (its GitHub id) plus
//! how far that heading sits above the viewport top, so inserting text above a
//! remembered heading does not move the reopened position (R-12, R-13). With no
//! heading above, the anchor is a raw scroll offset with an empty id, and an
//! at-top viewport forgets the entry (R-14). A remembered id that no longer
//! resolves opens at the top instead (R-15).
//!
//! Capture runs on the UI mailbox's clock: `poll` watches the scroll viewport's
//! reported offset and, 300 ms after the last change, writes the anchor to
//! `AppShared::positions` and queues one `StorePatch::Positions`. Nothing here
//! blocks the frame or touches the filesystem.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use lmdv_core::{DocStatus, DocumentId, ScrollAnchor};
use lmdv_md::MdDoc;
use lmdv_render::{footnote_key, heading_key};
use rune::Tx;

use crate::reader::{ARTICLE_SCROLL_KEY, ScrollSignal, ScrollSnapshot, ViewportAnchor};
use crate::window::WindowState;

/// Idle time after the last scroll before the position is remembered (R-12).
pub const POSITION_IDLE_SECONDS: f64 = 0.3;
/// How long a `--line` landing stays highlighted.
pub const LINE_FLASH_SECONDS: f64 = 1.4;
/// How long a heading's landing band stays painted (A-15: 1.2 s).
pub const LANDING_FLASH_SECONDS: f64 = 1.2;
/// How long without any scroll report means the jump had nowhere to go.
pub const LANDING_START_GRACE_SECONDS: f64 = 0.2;
/// How still the glide must be before the heading lights up (three frames).
pub const LANDING_STILL_SECONDS: f64 = 0.05;
/// A viewport within half a point of the top counts as the top (R-14).
const TOP_EPSILON: f32 = 0.5;

/// One `--line` target: the source line and the byte range painted for it.
#[derive(Clone, Debug, PartialEq)]
pub struct LineFlash {
    /// The document the line belongs to.
    pub doc: DocumentId,
    /// Source line, 1-based.
    pub line: usize,
    /// Painted byte range (usually the line's text).
    pub range: Range<usize>,
    /// Virtual clock time at which the highlight expires.
    pub until: f64,
}

/// The heading a jump landed on, painted for a moment (O-10/A-15).
#[derive(Clone, Debug, PartialEq)]
pub struct LandingFlash {
    /// The document the heading belongs to.
    pub doc: DocumentId,
    /// Index into [`lmdv_md::MdDoc::headings`].
    pub heading: usize,
    /// The heading block's source range; the renderer maps it to the drawn text.
    pub range: Range<usize>,
    /// Virtual clock time at which the band expires.
    pub until: f64,
}

/// Where one footnote's entry row and first reference sit, from the last frame.
///
/// Footnote jumps use the same measured glide as headings when the target is on
/// screen (OI-162). A reference is an inline link run with no element key, so
/// the top-level block that owns it stands in for its exact position.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeasuredFootnote {
    /// The footnote's label as written.
    pub label: String,
    /// The entry row's top below the article viewport's top.
    pub entry: Option<f32>,
    /// The first reference's owning block key and top below the viewport's top.
    pub reference: Option<(String, f32)>,
}

/// A heading jump holding the section line until its glide settles (O-09).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LandingWait {
    /// The document the heading belongs to.
    pub(crate) doc: DocumentId,
    /// Index into [`lmdv_md::MdDoc::headings`].
    pub(crate) heading: usize,
    /// The heading block's source range, when the model has one.
    pub(crate) range: Option<Range<usize>>,
    /// Clock time the jump was requested.
    started: f64,
    /// The scroll report count the jump armed at.
    last_report: u64,
    /// The last reported offset.
    last_offset: f32,
    /// Clock time of the last report that moved the page.
    last_change: f64,
    /// The page has reported a movement since the jump.
    moved: bool,
    /// The landing flash already started.
    flashed: bool,
}

/// Per-window reading state.
pub(crate) struct ReadingState {
    /// The reader viewport's latest report, shared with its `on_scroll_offset`.
    pub(crate) scroll: Rc<Cell<ScrollSnapshot>>,
    /// What caused the latest report, for the heading pin (O-04).
    pub(crate) scroll_signal: Rc<Cell<ScrollSignal>>,
    /// The last report `poll` observed; `None` means no frame has reported yet.
    pub(crate) last: Option<ScrollSnapshot>,
    /// Clock time of the last observed scroll change.
    idle_at: f64,
    /// The current idle period was already stored.
    pub(crate) settled: bool,
    /// A position waiting for the reader to exist (a load, a tab switch).
    pub(crate) pending: Option<ScrollAnchor>,
    /// A restore is in flight; at-top reports are not captured until it lands.
    pub(crate) restoring: bool,
    /// The nearest heading above the viewport, derived from the stored layout
    /// and the current scroll report (R-12).
    pub(crate) viewport_anchor: Cell<Option<ViewportAnchor>>,
    /// Every drawn heading's top relative to the viewport top; derived from
    /// [`Self::heading_layout`] minus the current scroll offset (O-12).
    pub(crate) heading_tops: std::cell::RefCell<Vec<crate::section::MeasuredHeading>>,
    /// Every measured heading's unscrolled document-space rect, relative to the
    /// article viewport's top at scroll offset zero.
    pub(crate) heading_layout: std::cell::RefCell<Vec<crate::section::MeasuredHeading>>,
    /// The measured footnote entries and first references in document space.
    pub(crate) footnote_layout: std::cell::RefCell<Vec<MeasuredFootnote>>,
    /// The measured top-level tables in document space.
    pub(crate) table_layout: std::cell::RefCell<Vec<crate::section::MeasuredTable>>,
    /// The reader view has stored this document's unscrolled layout; manually
    /// seeded relative measurements stay untouched until it has.
    pub(crate) layout_ready: Cell<bool>,
    /// Whether the keyboard focus ring currently overlaps the section line.
    pub(crate) focus_under_line: Cell<bool>,
    /// The reading progress hairline's live width fraction.
    pub(crate) progress: rune::Live<f32>,
    /// Whether the progress hairline is mounted (hidden at the top and on
    /// documents with nowhere to scroll, R-03).
    pub(crate) progress_shown: Cell<bool>,
    /// The top-level block at the viewport's top, from the last drawn frame;
    /// the reading anchor the keyboard's “Edit from here” uses (OI-098).
    pub(crate) reader_block: Cell<Option<usize>>,
    /// The scroll offset `reader_block` was measured at, so `poll_reading` can
    /// ask for one post-idle refresh after scrolling.
    pub(crate) reader_block_offset: Cell<Option<f32>>,
    /// The active `--line` highlight, if any.
    pub(crate) line_flash: Option<LineFlash>,
    /// A heading jump waiting for its glide to settle (O-09/O-10).
    pub(crate) landing: Option<LandingWait>,
    /// The heading landing band, once it lights up (O-10/A-15).
    pub(crate) landing_flash: Option<LandingFlash>,
    /// The drawn footnote entries and their first references (OI-162),
    /// relative to the viewport top.
    pub(crate) footnote_tops: std::cell::RefCell<Vec<MeasuredFootnote>>,
    /// The outline row the scroll spy last revealed (O-03).
    pub(crate) outline_revealed: Option<String>,
    /// The outline filter's keyboard cursor: the heading index the arrow keys
    /// are on (O-05). `None` while the filter has no visible row.
    pub(crate) outline_cursor: Cell<Option<usize>>,
}

impl Default for ReadingState {
    fn default() -> Self {
        Self {
            scroll: Rc::default(),
            scroll_signal: Rc::default(),
            last: None,
            idle_at: 0.0,
            settled: false,
            pending: None,
            restoring: false,
            viewport_anchor: Cell::default(),
            heading_tops: std::cell::RefCell::default(),
            heading_layout: std::cell::RefCell::default(),
            footnote_layout: std::cell::RefCell::default(),
            table_layout: std::cell::RefCell::default(),
            layout_ready: Cell::default(),
            focus_under_line: Cell::default(),
            progress: rune::Live::new(0.0),
            progress_shown: Cell::default(),
            reader_block: Cell::default(),
            reader_block_offset: Cell::default(),
            line_flash: None,
            landing: None,
            landing_flash: None,
            footnote_tops: std::cell::RefCell::default(),
            outline_revealed: None,
            outline_cursor: Cell::default(),
        }
    }
}

impl WindowState {
    /// The scroll cell the reader view writes into.
    pub(crate) fn scroll_cell(&self) -> Rc<Cell<ScrollSnapshot>> {
        self.reading.scroll.clone()
    }

    /// The report signal cell the reader view writes into (O-04).
    pub(crate) fn scroll_signal_cell(&self) -> Rc<Cell<ScrollSignal>> {
        self.reading.scroll_signal.clone()
    }

    /// This frame's scroll report signal.
    pub(crate) fn scroll_signal(&self) -> ScrollSignal {
        self.reading.scroll_signal.get()
    }

    /// The active tab's parsed model, when it has one.
    pub(crate) fn active_reader(&self) -> Option<Arc<MdDoc>> {
        self.active_tab().and_then(|tab| tab.view.reader.clone())
    }

    /// The scroll viewport's latest report, for the frame's anchor read.
    pub(crate) fn scroll_snapshot(&self) -> ScrollSnapshot {
        self.reading.scroll.get()
    }

    /// Records the nearest heading above the viewport (manual test seeding).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_viewport_anchor(&self, anchor: ViewportAnchor) {
        self.reading.viewport_anchor.set(Some(anchor));
    }

    /// Records the drawn headings' tops for this frame (O-12).
    ///
    /// The reading view now derives them in the refresh; test seeding can
    /// still set them directly while `layout_ready` is false.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_heading_tops(&self, tops: Vec<crate::section::MeasuredHeading>) {
        *self.reading.heading_tops.borrow_mut() = tops;
    }

    /// The last drawn top of heading `index`, relative to the viewport top.
    pub(crate) fn heading_top(&self, index: usize) -> Option<f32> {
        self.reading.heading_tops.borrow().iter().find(|heading| heading.index == index).map(|heading| heading.top)
    }

    /// Records this frame's drawn footnote entries and first references (OI-162).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_footnote_tops(&self, tops: Vec<MeasuredFootnote>) {
        *self.reading.footnote_tops.borrow_mut() = tops;
    }

    /// Stores the reader view's unscrolled document-space measurements.
    ///
    /// `headings`, `tables` and `footnotes` are relative to the article
    /// viewport's top with every scroll viewport at its top; the refresh
    /// derives the live relative measurements from them on every scroll frame
    /// without re-running the view.
    pub(crate) fn store_reader_layout(
        &self,
        headings: Vec<crate::section::MeasuredHeading>,
        tables: Vec<crate::section::MeasuredTable>,
        footnotes: Vec<MeasuredFootnote>,
        focus_under_line: bool,
    ) {
        *self.reading.heading_layout.borrow_mut() = headings;
        *self.reading.table_layout.borrow_mut() = tables;
        *self.reading.footnote_layout.borrow_mut() = footnotes;
        self.reading.focus_under_line.set(focus_under_line);
        self.reading.layout_ready.set(true);
    }

    /// Drops every reading-layout measurement and derived value (an edit, a
    /// scroll mode that is not reading, a tab switch or a reset).
    pub(crate) fn clear_reader_layout(&self) {
        self.reading.layout_ready.set(false);
        self.reading.heading_layout.borrow_mut().clear();
        self.reading.table_layout.borrow_mut().clear();
        self.reading.footnote_layout.borrow_mut().clear();
        self.reading.heading_tops.borrow_mut().clear();
        self.reading.footnote_tops.borrow_mut().clear();
        self.reading.focus_under_line.set(false);
        self.reading.progress_shown.set(false);
        self.reading.progress.set(0.0);
        self.reading.reader_block_offset.set(None);
    }

    /// Derives every scroll-dependent reading value on the frame clock.
    ///
    /// Runs in `poll` every frame and again at the end of the reader view's
    /// layout measurement, so a scroll frame re-runs no view: heading, table and
    /// footnote positions, the reading anchor, the progress hairline's live
    /// width and the section line all come from the stored unscrolled layout
    /// minus the current offset. Returns whether something the view draws
    /// changed: a published section-line frame or the hairline's visibility.
    pub(crate) fn refresh_reader_derived(&self) -> bool {
        let now = self.ui.last_now;
        let viewer = self
            .active_tab()
            .is_some_and(|tab| tab.view.mode == crate::window::Mode::Viewer && tab.view.reader.is_some());
        if !viewer {
            let changed = self.section_line.visible() || self.reading.progress_shown.get();
            self.section_line.clear();
            self.section_line.set_tables(Vec::new());
            self.clear_reader_layout();
            return changed;
        }
        let Some(doc) = self.active_reader() else { return false };
        let scroll = self.scroll_snapshot();
        let mut changed = false;
        if self.reading.layout_ready.get() {
            let offset = scroll.offset;
            {
                let layout = self.reading.heading_layout.borrow();
                let mut tops = self.reading.heading_tops.borrow_mut();
                tops.clear();
                tops.extend(layout.iter().map(|heading| crate::section::MeasuredHeading {
                    index: heading.index,
                    top: heading.top - offset,
                    bottom: heading.bottom - offset,
                }));
            }
            {
                let layout = self.reading.footnote_layout.borrow();
                let mut tops = self.reading.footnote_tops.borrow_mut();
                tops.clear();
                tops.extend(layout.iter().map(|footnote| MeasuredFootnote {
                    label: footnote.label.clone(),
                    entry: footnote.entry.map(|top| top - offset),
                    reference: footnote.reference.as_ref().map(|(key, top)| (key.clone(), top - offset)),
                }));
            }
            let tables: Vec<crate::section::MeasuredTable> = self
                .reading
                .table_layout
                .borrow()
                .iter()
                .map(|table| crate::section::MeasuredTable {
                    top: table.top - offset,
                    bottom: table.bottom - offset,
                    header: table.header,
                })
                .collect();
            self.section_line.set_tables(tables);
            let anchor =
                crate::reader::viewport_anchor_from_headings(&doc, &self.reading.heading_layout.borrow(), scroll);
            self.reading.viewport_anchor.set(Some(anchor));
        }
        if let Some(width) = crate::section::progress_width(scroll) {
            self.reading.progress.set(width);
            let shown = width > 0.001;
            if self.reading.progress_shown.get() != shown {
                self.reading.progress_shown.set(shown);
                changed = true;
            }
        } else {
            self.reading.progress.set(0.0);
            if self.reading.progress_shown.get() {
                self.reading.progress_shown.set(false);
                changed = true;
            }
        }
        changed |= crate::section::refresh_section_line(self, &doc, now);
        changed
    }

    /// Whether the reader block at the viewport top needs the one post-idle
    /// refresh commit after a scroll.
    fn reader_block_stale(&self, snapshot: ScrollSnapshot) -> bool {
        self.reading.layout_ready.get()
            && self.reading.reader_block_offset.get().is_none_or(|offset| (offset - snapshot.offset).abs() > 0.01)
    }

    /// A footnote jump target and its top below the viewport, from the last frame.
    fn footnote_target(&self, label: &str, back: bool) -> Option<Option<f32>> {
        let tops = self.reading.footnote_tops.borrow();
        let measured = tops.iter().find(|footnote| footnote.label == label)?;
        Some(if back { measured.reference.as_ref().map(|(_, top)| *top) } else { measured.entry })
    }

    /// Jumps to a footnote entry (`fn:`) or back to its first reference
    /// (`fnref:`), gliding like a heading when the target is on screen (OI-162).
    ///
    /// The destination comes from the last frame's drawing, so it lands the
    /// target just below the viewport top exactly as an outline jump does. A
    /// target that is scrolled out of view takes the instant key request
    /// instead: a long jump across the page should not animate every line.
    /// Reduced motion turns the glide into one frame in Rune itself (A-15).
    /// O-11: a footnote is not a heading, so the section line does not step
    /// aside; when it covers the landing point the target keeps
    /// [`crate::section::SECTION_LINE_HEIGHT`] clear of it.
    pub(crate) fn jump_to_footnote(&mut self, label: &str, back: bool, tx: &mut Tx) {
        let scroll = self.reading.scroll.get();
        let top = self.footnote_target(label, back).flatten();
        let inset = self.jump_reserve(top.unwrap_or(0.0));
        match footnote_glide(scroll, top, inset) {
            Some(y) => tx.scroll_to(ARTICLE_SCROLL_KEY, 0.0, y),
            None => {
                // A reference jumps to the block the model puts it in; an entry
                // is keyed by its own row. A document without the definition
                // has nothing to scroll to.
                let Some(key) = self.footnote_target_key(label, back) else { return };
                tx.scroll_key_to(key, inset);
            }
        }
    }

    /// The top reserve a non-heading jump must clear (O-11).
    ///
    /// `target_top` is the target's last measured top below the viewport top,
    /// or 0 when the frame did not measure it. [`crate::nav::landing_inset`]
    /// adds a stuck table header's measured height, which also hides the
    /// section line (O-09): the header's height is then the whole cover.
    /// Otherwise a visible section line covers the top
    /// [`crate::section::SECTION_LINE_HEIGHT`] points — the height its element
    /// is drawn at, not a guessed margin — so the jump moves below it.
    pub(crate) fn jump_reserve(&self, target_top: f32) -> f32 {
        jump_inset(&self.section_line.tables(), self.reading.scroll.get(), target_top, self.section_line.visible())
    }

    /// The element key an off-screen footnote jump names, from the last frame.
    fn footnote_target_key(&self, label: &str, back: bool) -> Option<String> {
        if !back {
            return Some(footnote_key(label));
        }
        if let Some((key, _)) = self
            .reading
            .footnote_tops
            .borrow()
            .iter()
            .find(|footnote| footnote.label == label)
            .and_then(|footnote| footnote.reference.as_ref())
        {
            return Some(key.clone());
        }
        // A frame that has not measured the reference yet still knows the block
        // the model puts it in, so the instant jump has a real target.
        let doc = self.active_reader()?;
        let footnote = doc.footnotes.iter().find(|footnote| footnote.label == label)?;
        let index = doc.block_index_at(footnote.first_ref.as_ref()?.start)?;
        doc.block_key(index).map(str::to_owned)
    }

    /// The heading id stored for `anchor`, or a raw-offset marker.
    ///
    /// The id is the heading's GitHub slug so an edit above it keeps pointing
    /// at the same section (R-13). A stale index-shaped id (`h7`) is honored
    /// when it names a heading; anything unknown is `None` (R-15).
    pub(crate) fn anchor_key(doc: &MdDoc, id: &str) -> Option<String> {
        if let Some(index) = id.strip_prefix('h').and_then(|digits| digits.parse::<usize>().ok())
            && index < doc.headings.len()
        {
            return Some(heading_key(index));
        }
        doc.resolve_heading(id).map(heading_key)
    }

    /// Schedules a restore of `anchor` once the active tab can scroll.
    ///
    /// Called on every tab switch, load completion and reopen. Every anchor is
    /// queued, the top included: the article's scroll viewport keeps its offset
    /// across tabs because its key is stable, so a top anchor has to move the
    /// viewport back instead of trusting the new tab to start there. Without
    /// it a short or medium page opens at the previous document's offset — the
    /// nearest heading above — and its progress hairline starts part way.
    pub(crate) fn begin_restore(&mut self, anchor: &ScrollAnchor) {
        // The previous tab's last offset must not look like this tab's first
        // report; the new viewport writes its own offset after this.
        self.reading.scroll.set(ScrollSnapshot::default());
        self.reading.scroll_signal.set(ScrollSignal::default());
        self.reading.last = None;
        self.reading.settled = false;
        self.reading.restoring = !anchor.is_top();
        self.reading.viewport_anchor.set(None);
        self.reading.reader_block.set(None);
        self.clear_reader_layout();
        self.reading.pending = Some(anchor.clone());
        // A new reading place: no key target, `g g` window or pinned heading
        // carries over from the tab or document that was in front (R-06–R-09).
        self.reading_keys.reset();
        // A heading jump of the tab that was in front is not this page's.
        self.reading.landing = None;
        self.reading.landing_flash = None;
        // A new tab in front or a reload: the section line's old path is gone.
        self.section_line.reset();
    }

    /// Issues the pending restore once the article is on screen.
    ///
    /// A position that names a heading waits for the model, because the heading
    /// key does not exist until the renderer has drawn it. An unknown id opens
    /// at the top instead (R-15).
    ///
    /// The old document's offset can be the first report the new tab makes
    /// (the scroll viewport keeps its state by key); that inherited report is
    /// not the reader moving and never cancels the restore. Only Rune's own
    /// hand verdict — a wheel, a drag, a key or an instant request — does.
    pub(crate) fn apply_pending_scroll(&mut self, tx: &mut Tx) {
        let Some(anchor) = self.reading.pending.clone() else { return };
        // The reader moved before the restore could land (the file was still
        // parsing, or the user scrolled on the first frame). Never override a
        // position the user chose: drop the pending restore instead of
        // snapping the article back.
        if self.scroll_signal().by_hand {
            self.reading.pending = None;
            self.reading.restoring = false;
            return;
        }
        let ready = self.active_tab().is_some_and(|tab| {
            tab.document().is_some_and(|doc| matches!(*doc.status.borrow(), DocStatus::Ready))
                && tab.view.reader.is_some()
        });
        if !ready {
            return;
        }
        self.reading.pending = None;
        if anchor.is_top() {
            self.reading.restoring = false;
            // R-14: always move the viewport to the top. A fresh viewport does
            // not necessarily start there when its key was the last document's.
            tx.scroll_to_y(ARTICLE_SCROLL_KEY, 0.0);
            return;
        }
        if anchor.id.is_empty() {
            tx.scroll_to_y(ARTICLE_SCROLL_KEY, anchor.offset);
            return;
        }
        let key = self
            .active_tab()
            .and_then(|tab| tab.view.reader.clone())
            .and_then(|doc| Self::anchor_key(&doc, &anchor.id));
        match key {
            Some(key) => tx.scroll_key_to(key, -anchor.offset),
            // R-15: a remembered heading that is gone opens at the top.
            None => tx.scroll_to_y(ARTICLE_SCROLL_KEY, 0.0),
        }
    }

    /// Stores the active tab's current position in memory and, for a file, in
    /// the position table. Safe to call on tab switch, close and quit.
    pub(crate) fn capture_active_position(&mut self) {
        // The preview's scroll is not a reading position (E-07).
        if self.active_tab().is_some_and(|tab| tab.view.mode == crate::window::Mode::Editor) {
            return;
        }
        // The cell is newer than the last `poll` observation; `last` only says
        // that this tab has reported at least once since the last switch.
        if self.reading.last.is_none() {
            return;
        }
        let snapshot = self.reading.scroll.get();
        if self.reading.restoring {
            if snapshot.is_top() {
                return;
            }
            self.reading.restoring = false;
        }
        let Some(tab) = self.active_tab() else { return };
        let Some(doc) = tab.view.reader.clone() else { return };
        let anchor = anchor_for(&doc, snapshot, self.reading.viewport_anchor.get());
        if tab.view.anchor == anchor {
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.view.anchor = anchor.clone();
        }
        let path = self.active_tab().and_then(|tab| tab.document()).and_then(|doc| {
            let key = doc.key.borrow();
            key.path().map(std::path::Path::to_path_buf)
        });
        if let Some(path) = path {
            self.shared.remember_position(&path, &anchor);
        }
    }

    /// Recomputes the active tab's reading time when its model changed (R-04).
    ///
    /// Only the reading view keeps it up to date: the editor's preview reparses on
    /// every pause, and the inline time is hidden while editing anyway (R-05).
    /// A document that opens straight into edit mode (or a session's restored
    /// editor) still gets its first count, which the hover card keeps; leaving
    /// the editor asks for the edited model's count.
    pub(crate) fn refresh_reading_stats(&mut self) -> bool {
        let Some(tab) = self.active_tab() else { return false };
        if tab.view.mode == crate::window::Mode::Editor && tab.view.reading_revision.is_some() {
            return false;
        }
        let (Some(model), Some(revision)) = (tab.view.reader.clone(), tab.view.reader_revision) else {
            return false;
        };
        if tab.view.reading_revision == Some(revision) {
            return false;
        }
        let stats = crate::reading_meta::reading_stats(&model);
        let Some(tab) = self.active_tab_mut() else { return false };
        tab.view.reading = Some(stats);
        tab.view.reading_revision = Some(revision);
        true
    }

    /// Watches the scroll viewport and stores the anchor after 300 ms of rest.
    ///
    /// The first report after a switch starts a new idle period; the timer only
    /// asks for one wake, so an idle window draws nothing.
    pub(crate) fn poll_reading(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.active_tab().is_none_or(|tab| tab.view.reader.is_none() || tab.view.mode == crate::window::Mode::Editor)
        {
            return false;
        }
        let snapshot = self.reading.scroll.get();
        match self.reading.last {
            Some(previous) if previous == snapshot => {}
            _ => {
                self.reading.last = Some(snapshot);
                self.reading.idle_at = now;
                self.reading.settled = false;
                if self.reading.restoring && !snapshot.is_top() {
                    self.reading.restoring = false;
                }
                tx.wake_at(now + POSITION_IDLE_SECONDS);
                // The section line waits 120 ms after the last fast frame (O-09);
                // this frame lets it appear once the page has stopped.
                tx.wake_at(now + crate::section::SECTION_SETTLE_SECONDS + 0.02);
                return false;
            }
        }
        if self.reading.settled {
            return false;
        }
        if self.reading.restoring && snapshot.is_top() {
            return false;
        }
        let mut changed = false;
        if now >= self.reading.idle_at + POSITION_IDLE_SECONDS {
            self.reading.settled = true;
            self.capture_active_position();
            // The reading block is measured by the view from `Cx::layout`; with
            // scrolling no longer re-running the view, one settled refresh keeps
            // “Edit from here”, bookmarks and annotations on the right block.
            changed = self.reader_block_stale(snapshot);
        }
        changed
    }

    /// Consumes the active tab's `--line` target: lands on its block.
    ///
    /// `line_starts[line - 1]` maps the requested line to its first byte, and
    /// `MdDoc::block_index_at` to the top-level block that owns it. A line in
    /// the leading front matter has no `MdDoc` block; it targets the card the
    /// renderer draws there. The paint range is kept in [`LineFlash`] for the
    /// find/`--line` highlight work (OI-043): the renderer has no paint-only
    /// highlight API yet.
    ///
    /// O-11: `--line` is never a heading jump, even when the line belongs to a
    /// heading. The section line therefore keeps its place and the landing
    /// clears it (or a stuck table header) through [`Self::jump_reserve`].
    pub(crate) fn apply_line_target(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(tab) = self.active_tab() else { return false };
        let Some(requested) = tab.view.line else { return false };
        let Some(reader) = tab.view.reader.clone() else { return false };
        let doc = tab.document_id();
        let line = requested.max(1).min(reader.line_count().max(1));
        let key = crate::reader::block_key_at_line(&reader, line)
            .or_else(|| front_matter_line(&reader, line).then(|| lmdv_render::FRONT_MATTER_KEY.to_owned()));
        let range = crate::reader::line_range(&reader, line).unwrap_or(0..0);
        if let Some(tab) = self.active_tab_mut() {
            tab.view.line = None;
        }
        // A `--line` has no measured top: 0 asks `landing_inset` whether a
        // stuck header covers the viewport's own top, which is where the
        // instant request puts the block's top.
        let inset = self.jump_reserve(0.0);
        if let Some(key) = key {
            tx.scroll_key_to(key, inset);
        }
        if let Some(doc) = doc {
            self.reading.line_flash = Some(LineFlash { doc, line, range, until: now + LINE_FLASH_SECONDS });
            tx.wake_at(now + LINE_FLASH_SECONDS);
        }
        true
    }

    /// Clears an expired `--line` highlight. True when the view changed.
    pub(crate) fn expire_line_flash(&mut self, now: f64) -> bool {
        let expired = self.reading.line_flash.as_ref().is_some_and(|flash| now >= flash.until);
        if expired {
            self.reading.line_flash = None;
        }
        expired
    }

    /// Arms a heading jump: the section line stays away and the heading lights
    /// up only once the glide has settled (O-09/O-10, A-15).
    ///
    /// Called by `WindowState::scroll_to_heading` as it issues the scroll
    /// request. The heading block's source range is what the renderer paints; a
    /// heading without a rendered block (a footnote definition) has none and
    /// only holds the line. Returns whether a wait was armed: a jump without a
    /// document has nothing to wait for.
    pub(crate) fn expect_landing(&mut self, heading: usize, now: f64) -> bool {
        let Some(doc) = self.active_tab().and_then(|tab| tab.view.reader.clone()) else { return false };
        let Some(document) = self.active_document_id() else { return false };
        let range = doc
            .headings
            .get(heading)
            .and_then(|heading| doc.block_spans.get(heading.block))
            .map(|span| span.source.clone());
        let scroll = self.reading.scroll.get();
        self.reading.landing = Some(LandingWait {
            doc: document,
            heading,
            range,
            started: now,
            last_report: self.scroll_signal().report,
            last_offset: scroll.offset,
            last_change: now,
            moved: false,
            flashed: false,
        });
        self.reading.landing_flash = None;
        true
    }

    /// The reader took the page over while a heading jump was landing: forget
    /// the flash and let the line return after its settle (O-04/OI-142).
    ///
    /// A key, a page or a taken wheel is the reader's own motion, not the
    /// jump's glide.
    pub(crate) fn cancel_landing(&mut self, now: f64, tx: &mut Tx) {
        if self.reading.landing.is_none() {
            return;
        }
        self.reading.landing = None;
        self.reading.landing_flash = None;
        self.section_line.release_hold();
        tx.wake_at(now + crate::section::SECTION_SETTLE_SECONDS + 0.02);
    }

    /// Watches a heading jump's glide and lights the heading once it lands.
    ///
    /// The flash starts when the page has been still for
    /// [`LANDING_STILL_SECONDS`] (the original's three still frames), or at
    /// once for an instant jump such as reduced motion's (A-15). The section
    /// line is released at the same threshold the outline's pin uses
    /// ([`crate::reading_keys::PIN_IDLE_SECONDS`]) after the last movement, so
    /// it stays away through a slow glide instead of a fixed 250 ms. A jump
    /// with nowhere to go settles after [`LANDING_START_GRACE_SECONDS`].
    /// True when the view changed (a flash appeared, ended or the line woke).
    pub(crate) fn poll_landing(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = self.expire_landing_flash(now);
        let Some(wait) = self.reading.landing.clone() else { return changed };
        let mut wait = wait;
        let signal = self.scroll_signal();
        let offset = self.reading.scroll.get().offset;
        let mut instant = false;
        if signal.report != wait.last_report {
            let was_moved = wait.moved;
            let delta = (offset - wait.last_offset).abs();
            wait.last_report = signal.report;
            if delta > 0.5 {
                wait.moved = true;
                wait.last_offset = offset;
                wait.last_change = now;
            }
            // A wheel or a drag that moved nothing, and an instant request's
            // first report (reduced motion, a jump with no distance to glide),
            // mean the page is already where it is going.
            if signal.by_hand && (!was_moved || delta <= 0.5) {
                instant = true;
            }
        }
        let flash_due = instant
            || (!wait.moved && now >= wait.started + LANDING_START_GRACE_SECONDS)
            || (wait.moved && now >= wait.last_change + LANDING_STILL_SECONDS);
        let hold_due = instant
            || (!wait.moved && now >= wait.started + LANDING_START_GRACE_SECONDS)
            || (wait.moved && now >= wait.last_change + crate::section::SECTION_GLIDE_HOLD_SECONDS);
        if flash_due
            && !wait.flashed
            && let Some(range) = wait.range.clone().filter(|range| !range.is_empty())
        {
            wait.flashed = true;
            self.reading.landing_flash =
                Some(LandingFlash { doc: wait.doc, heading: wait.heading, range, until: now + LANDING_FLASH_SECONDS });
            tx.wake_at(now + LANDING_FLASH_SECONDS);
            changed = true;
        }
        if hold_due {
            self.section_line.release_hold();
            self.reading.landing = None;
            // The line may now appear after its own 120 ms settle (O-09).
            tx.wake_at(now + crate::section::SECTION_SETTLE_SECONDS + 0.02);
            changed = true;
        } else {
            let flash_at = if wait.moved {
                wait.last_change + LANDING_STILL_SECONDS
            } else {
                wait.started + LANDING_START_GRACE_SECONDS
            };
            let hold_at = if wait.moved {
                wait.last_change + crate::section::SECTION_GLIDE_HOLD_SECONDS
            } else {
                wait.started + LANDING_START_GRACE_SECONDS
            };
            if !wait.flashed {
                tx.wake_at(flash_at.max(now) + 0.001);
            }
            tx.wake_at(hold_at.max(now) + 0.001);
            self.reading.landing = Some(wait);
        }
        changed
    }

    /// Clears an expired landing band. True when the view changed.
    pub(crate) fn expire_landing_flash(&mut self, now: f64) -> bool {
        let expired = self.reading.landing_flash.as_ref().is_some_and(|flash| now >= flash.until);
        if expired {
            self.reading.landing_flash = None;
        }
        expired
    }
}

/// The stored anchor for one viewport report.
///
/// At the top the anchor is empty (R-14); below it, the nearest heading above
/// the viewport becomes the anchor id and the distance becomes its offset
/// (R-12). Without a heading the report is a raw offset, which older position
/// files already contain.
pub(crate) fn anchor_for(doc: &MdDoc, snapshot: ScrollSnapshot, viewport: Option<ViewportAnchor>) -> ScrollAnchor {
    if snapshot.offset <= TOP_EPSILON {
        return ScrollAnchor::top();
    }
    if let Some(viewport) = viewport.filter(|viewport| !viewport.top)
        && let Some(heading) = viewport.heading.and_then(|index| doc.headings.get(index))
        && !heading.id.is_empty()
    {
        return ScrollAnchor { id: heading.id.clone(), offset: viewport.offset.max(0.0) };
    }
    ScrollAnchor { id: String::new(), offset: snapshot.offset }
}

/// Where a footnote jump glides to, or `None` when its target is out of view
/// and the jump should be instant (OI-162).
///
/// `top` is the target's last measured top below the viewport's top. A target
/// that is on screen lands like a heading ([`crate::nav::heading_destination`]),
/// so the glide and the section line behave the same; one above the viewport or
/// below its bottom takes the instant key request instead.
pub(crate) fn footnote_glide(scroll: ScrollSnapshot, top: Option<f32>, inset: f32) -> Option<f32> {
    let viewport = scroll.viewport.max(0.0);
    top.filter(|top| top.is_finite() && *top >= 0.0 && *top < viewport)
        .map(|top| crate::nav::heading_destination(scroll, top, inset))
}

/// The top reserve a non-heading jump clears (O-11).
///
/// The base is [`crate::nav::JUMP_INSET`] plus a stuck table header's measured
/// height ([`crate::nav::landing_inset`]). A stuck header also hides the
/// section line (O-09), so its height is the whole cover and the line adds
/// nothing. Otherwise a visible line covers the top
/// [`crate::section::SECTION_LINE_HEIGHT`] points — the height the line's
/// element is drawn at — and the target moves below it.
pub(crate) fn jump_inset(
    tables: &[crate::section::MeasuredTable],
    scroll: ScrollSnapshot,
    target_top: f32,
    line_visible: bool,
) -> f32 {
    let inset = crate::nav::landing_inset(tables, scroll, target_top);
    if inset > crate::nav::JUMP_INSET {
        inset
    } else if line_visible {
        inset + crate::section::SECTION_LINE_HEIGHT
    } else {
        inset
    }
}

/// Whether `line` (1-based) sits in the leading front matter, before the first
/// `MdDoc` block, so a `--line` jump has no block key of its own (O-11).
pub(crate) fn front_matter_line(doc: &MdDoc, line: usize) -> bool {
    if doc.front_matter.is_none() {
        return false;
    }
    let Some(first_block) = doc.block_spans.first().map(|span| span.source.start) else {
        // A document that is only front matter: every line belongs to the card.
        return true;
    };
    doc.line_starts.get(line.max(1) - 1).is_some_and(|start| (*start as usize) < first_block)
}

/// Where each footnote's entry and first reference sit in the unscrolled
/// document layout, relative to the article viewport's top (OI-162).
///
/// Runs in the reader view, which is the only place with layout access. A
/// footnote entry is a keyed row; its first reference is an inline link with no
/// element key, so the top-level block that owns it is measured instead. An
/// element the frame has not mounted is left unmeasured, and its jump stays
/// instant. `Cx::layout` is unscrolled, so scrolling never re-runs the view
/// through these reads; the refresh subtracts the current offset.
pub fn measure_footnotes<S>(cx: &rune::Cx<S>, doc: &MdDoc, viewport_top: f32) -> Vec<MeasuredFootnote> {
    doc.footnotes
        .iter()
        .map(|footnote| {
            let entry = cx.layout(&footnote_key(&footnote.label)).map(|rect| rect[1] - viewport_top);
            let reference = footnote.first_ref.as_ref().and_then(|range| {
                let index = doc.block_index_at(range.start)?;
                let key = doc.block_key(index)?;
                let top = cx.layout(key)?[1] - viewport_top;
                Some((key.to_owned(), top))
            });
            MeasuredFootnote { label: footnote.label.clone(), entry, reference }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use lmdv_core::{DocumentKey, ScrollAnchor};
    use lmdv_io::store::PositionTable;
    use rune::Tx;
    use std::path::PathBuf;
    use tempfile::TempDir;

    use super::*;
    use crate::reader::ScrollSnapshot;
    use crate::test_support;

    fn window(temp: &TempDir) -> WindowState {
        WindowState::new(test_support::shared(temp))
    }

    #[test]
    fn a_resting_viewport_is_remembered_after_three_hundred_ms() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let tab = state.open_synthetic("Note", "# Note\n\nBody\n");
        state.reading.scroll.set(ScrollSnapshot { offset: 240.0, max: 1200.0, viewport: 700.0 });

        let mut tx = Tx::default();
        state.poll_reading(0.0, &mut tx);
        state.poll_reading(0.2, &mut tx);
        assert_eq!(state.tab(tab).map(|tab| tab.view.anchor.offset), Some(0.0), "not yet idle");

        state.poll_reading(0.31, &mut tx);
        assert_eq!(state.tab(tab).map(|tab| tab.view.anchor.offset), Some(240.0));
    }

    #[test]
    fn at_top_forgets_the_anchor() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let tab = state.open_synthetic("Note", "# Note\n");
        state.reading.scroll.set(ScrollSnapshot { offset: 180.0, ..ScrollSnapshot::default() });
        let mut tx = Tx::default();
        state.poll_reading(0.0, &mut tx);
        state.poll_reading(1.0, &mut tx);
        state.poll_reading(2.0, &mut tx);
        assert!(!state.tab(tab).map(|tab| tab.view.anchor.is_top()).unwrap_or(false));

        state.reading.scroll.set(ScrollSnapshot::default());
        state.poll_reading(3.0, &mut tx);
        state.poll_reading(4.0, &mut tx);
        assert!(state.tab(tab).map(|tab| tab.view.anchor.is_top()).unwrap_or(false));
    }

    #[test]
    fn a_file_position_is_queued_in_the_shared_table() {
        let temp = TempDir::new().unwrap();
        let shared = test_support::shared(&temp);
        let mut state = WindowState::new(shared.clone());
        let path = PathBuf::from("/tmp/lmdv-app-position/note.md");
        let key = DocumentKey::File(path.clone());
        let id = shared.docs_mut().allocate_id();
        let doc =
            std::rc::Rc::new(lmdv_core::Document::ready(id, key, "note.md", lmdv_core::SourceBuffer::new("# Note\n")));
        shared.docs_mut().insert_ready(doc.clone());
        shared.store_parsed(id, 0, Ok(std::sync::Arc::new(lmdv_md::parse("# Note\n"))));
        let tab = state.attach_document(doc);

        state.reading.scroll.set(ScrollSnapshot { offset: 96.0, ..ScrollSnapshot::default() });
        let mut tx = Tx::default();
        state.poll_reading(0.0, &mut tx);
        state.poll_reading(0.5, &mut tx);
        assert_eq!(state.tab(tab).map(|tab| tab.view.anchor.offset), Some(96.0));

        let positions: PositionTable = shared.positions().clone();
        assert_eq!(positions.get(&path).map(|anchor| anchor.offset), Some(96.0));
    }

    #[test]
    fn an_opened_file_starts_from_its_remembered_position() {
        let temp = TempDir::new().unwrap();
        let shared = test_support::shared(&temp);
        let mut state = WindowState::new(shared.clone());
        let path = PathBuf::from("/tmp/lmdv-app-position/restored.md");
        let id = shared.docs_mut().allocate_id();
        let doc = std::rc::Rc::new(lmdv_core::Document::ready(
            id,
            DocumentKey::File(path.clone()),
            "restored.md",
            lmdv_core::SourceBuffer::new("# Restored\n\nBody\n"),
        ));
        shared.docs_mut().insert_ready(doc.clone());
        shared.store_parsed(id, 0, Ok(std::sync::Arc::new(lmdv_md::parse("# Restored\n\nBody\n"))));
        shared.remember_position(&path, &ScrollAnchor { id: String::new(), offset: 120.0 });

        let tab = state.attach_document(doc);
        assert_eq!(state.tab(tab).map(|tab| tab.view.anchor.offset), Some(120.0));
        assert_eq!(state.reading.pending.as_ref().map(|anchor| anchor.offset), Some(120.0));
    }

    #[test]
    fn a_line_target_lands_on_its_block_and_flashes() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let tab = state.open_synthetic("Long", "# One\n\nfirst\n\n## Two\n\nsecond\n");
        state.set_pending_line(7);
        let mut tx = Tx::default();
        assert!(state.apply_line_target(2.0, &mut tx));
        assert_eq!(state.tab(tab).and_then(|tab| tab.view.line), None, "the target is consumed");
        let flash = state.reading.line_flash.clone().expect("the line is painted");
        assert_eq!(flash.line, 7);
        assert_eq!(&"# One\n\nfirst\n\n## Two\n\nsecond\n"[flash.range], "second");
        assert_eq!(flash.doc, state.active_document_id().expect("a document"));
        assert!(flash.until > 2.0);

        assert!(state.expire_line_flash(flash.until + 0.1));
        assert!(state.reading.line_flash.is_none());
    }

    #[test]
    fn a_jump_reserves_the_measured_section_line_and_a_stuck_table_header() {
        let scroll = ScrollSnapshot { offset: 100.0, max: 2000.0, viewport: 700.0 };
        assert_eq!(jump_inset(&[], scroll, 40.0, false), 24.0, "O-11: the plain L-01 margin");
        assert_eq!(
            jump_inset(&[], scroll, 40.0, true),
            24.0 + crate::section::SECTION_LINE_HEIGHT,
            "a visible line covers the 24-point landing; the drawn line height moves it clear"
        );
        let stuck = [crate::section::MeasuredTable { top: -30.0, bottom: 200.0, header: 38.0 }];
        assert_eq!(
            jump_inset(&stuck, scroll, 40.0, true),
            24.0 + 38.0,
            "a stuck header hides the line and its measured height is the whole cover"
        );
    }

    #[test]
    fn a_line_jump_reserves_a_visible_section_line() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Line", "# One\n\nfirst\n\n## Two\n\nsecond\n");
        assert_eq!(state.jump_reserve(0.0), 24.0, "no line: the plain L-01 margin");
        state.section_line.publish(crate::section::SectionLineFrame {
            segments: vec![crate::section::SectionSegment { heading: 0, text: "One".to_owned() }],
        });
        assert_eq!(
            state.jump_reserve(0.0),
            24.0 + crate::section::SECTION_LINE_HEIGHT,
            "O-11: a `--line` jump clears the visible line, heading line or not"
        );
        state.section_line.reset();
    }

    #[test]
    fn a_line_in_the_front_matter_targets_its_card() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut source = String::from("---\ntitle: Hello\n---\n\n# Page\n\n");
        for index in 0..60 {
            source.push_str(&format!("Paragraph {index} fills the page so the card can scroll away.\n\n"));
        }
        state.open_synthetic("Front matter", &source);
        let doc = state.active_reader().expect("a model");
        assert!(front_matter_line(&doc, 2), "the title line is before the first block");
        assert!(!front_matter_line(&doc, 5), "the first heading is not");
        let only = lmdv_md::parse("---\ntitle: Only\n---\n");
        assert!(front_matter_line(&only, 2), "a document that is only front matter has no blocks");
        state.set_pending_line(2);
        let mut tx = Tx::default();
        assert!(state.apply_line_target(2.0, &mut tx));
        let flash = state.reading.line_flash.clone().expect("the line is painted");
        assert_eq!(&source[flash.range], "title: Hello", "the front matter line still flashes");

        let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.update(|_, tx| tx.scroll_to_y(ARTICLE_SCROLL_KEY, 600.0));
        for _ in 0..4 {
            runtime.frame(1.0 / 60.0);
        }
        let mid = runtime.state.reading.scroll.get();
        assert!(mid.offset > 100.0, "the page scrolled away from the card: {mid:?}");
        runtime.update(|state, tx| {
            state.set_pending_line(2);
            state.apply_line_target(tx.clock(), tx);
        });
        for _ in 0..8 {
            runtime.frame(1.0 / 60.0);
        }
        let end = runtime.state.reading.scroll.get();
        assert!(end.offset < 100.0, "the front matter card is back in view: {end:?}");
    }

    #[test]
    fn a_heading_jump_flashes_after_the_glide_settles_not_before() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# One\n\nBody\n\n## Two\n\nMore\n");
        let mut tx = Tx::default();
        let doc = state.active_reader().expect("a model");
        let target = doc.headings.iter().position(|heading| heading.text == "Two").expect("the h2");
        state.scroll_to_heading(&lmdv_render::heading_key(target), &mut tx);
        assert!(state.reading.landing.is_some(), "the jump waits for its glide");
        assert!(state.reading.landing_flash.is_none(), "nothing is painted before it lands");

        // The glide reports moving frames.
        state.reading.scroll.set(ScrollSnapshot { offset: 40.0, max: 1000.0, viewport: 700.0 });
        state.reading.scroll_signal.set(ScrollSignal { report: 1, by_hand: false });
        assert!(!state.poll_landing(0.02, &mut tx));
        assert!(state.reading.landing_flash.is_none());
        state.reading.scroll.set(ScrollSnapshot { offset: 120.0, max: 1000.0, viewport: 700.0 });
        state.reading.scroll_signal.set(ScrollSignal { report: 2, by_hand: false });
        assert!(!state.poll_landing(0.10, &mut tx));

        // Three still frames later (50 ms) the heading lights up.
        assert!(!state.poll_landing(0.13, &mut tx), "still inside the still window");
        assert!(state.poll_landing(0.16, &mut tx));
        let flash = state.reading.landing_flash.clone().expect("the landing band");
        assert_eq!(flash.heading, target);
        assert!((flash.until - (0.16 + LANDING_FLASH_SECONDS)).abs() < 0.001);
        assert!(state.reading.landing.is_some(), "the line's hold is still on");

        // The section line's hold ends after the outline pin's settle, not 50 ms.
        assert!(!state.poll_landing(0.30, &mut tx), "the hold still runs");
        assert!(state.poll_landing(0.36, &mut tx), "the glide has landed");
        assert!(state.reading.landing.is_none());
        assert!(state.reading.landing_flash.is_some(), "the band outlives the hold");

        // 1.2 s after it lit up, the band clears.
        assert!(!state.poll_landing(flash.until - 0.01, &mut tx));
        assert!(state.poll_landing(flash.until + 0.01, &mut tx));
        assert!(state.reading.landing_flash.is_none());
    }

    #[test]
    fn an_instant_jump_lights_up_at_once() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# One\n\nBody\n\n## Two\n\nMore\n");
        let mut tx = Tx::default();
        let doc = state.active_reader().expect("a model");
        let target = doc.headings.iter().position(|heading| heading.text == "Two").expect("the h2");
        state.scroll_to_heading(&lmdv_render::heading_key(target), &mut tx);
        // Reduced motion's cut: one by-hand report, the whole distance.
        state.reading.scroll.set(ScrollSnapshot { offset: 480.0, max: 1000.0, viewport: 700.0 });
        state.reading.scroll_signal.set(ScrollSignal { report: 1, by_hand: true });
        assert!(state.poll_landing(0.016, &mut tx));
        assert!(state.reading.landing_flash.is_some(), "a reduced-motion jump is already home");
        assert!(state.reading.landing.is_none(), "and the line may come back");
    }

    #[test]
    fn a_jump_with_nowhere_to_go_settles_after_its_grace() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# One\n\nBody\n\n## Two\n\nMore\n");
        let mut tx = Tx::default();
        let doc = state.active_reader().expect("a model");
        let target = doc.headings.iter().position(|heading| heading.text == "Two").expect("the h2");
        state.scroll_to_heading(&lmdv_render::heading_key(target), &mut tx);
        assert!(!state.poll_landing(0.05, &mut tx), "no report yet");
        assert!(state.poll_landing(0.25, &mut tx), "the start grace released it");
        assert!(state.reading.landing_flash.is_some());
        assert!(state.reading.landing.is_none());
    }

    #[test]
    fn restore_requests_clamp_to_a_ready_document() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# Note\n\nBody\n");
        let anchor = ScrollAnchor { id: String::new(), offset: 320.0 };
        state.begin_restore(&anchor);
        assert!(state.reading.pending.is_some());
        state.apply_pending_scroll(&mut Tx::default());
        assert!(state.reading.pending.is_none(), "the active tab is a ready synthetic document");
    }

    #[test]
    fn a_position_below_a_heading_stores_the_heading_id() {
        let doc = lmdv_md::parse("# Top\n\nText\n\n## Second\n\nMore\n");
        let viewport = ViewportAnchor { heading: Some(1), offset: 64.0, top: false };
        let anchor = anchor_for(&doc, ScrollSnapshot { offset: 500.0, ..ScrollSnapshot::default() }, Some(viewport));
        assert_eq!(anchor.id, doc.headings[1].id, "the GitHub slug, not the index");
        assert_eq!(anchor.offset, 64.0);
        assert!(!anchor.is_top());

        let raw = anchor_for(&doc, ScrollSnapshot { offset: 500.0, ..ScrollSnapshot::default() }, None);
        assert_eq!(raw, ScrollAnchor { id: String::new(), offset: 500.0 }, "no heading above is a raw offset");

        let top = anchor_for(&doc, ScrollSnapshot::default(), Some(viewport));
        assert!(top.is_top(), "the top forgets the entry (R-14)");
    }

    #[test]
    fn a_remembered_heading_id_resolves_to_its_rendered_key() {
        let doc = lmdv_md::parse("# Top\n\n## Second\n\n### Third\n");
        let key = WindowState::anchor_key(&doc, &doc.headings[2].id).expect("the slug resolves");
        assert_eq!(key, "h2");
        assert_eq!(WindowState::anchor_key(&doc, "h1").as_deref(), Some("h1"), "index ids still work");
        assert_eq!(WindowState::anchor_key(&doc, "gone"), None, "R-15 falls back to the top");
    }

    #[test]
    fn a_heading_anchor_waits_for_the_model_then_restores() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# Top\n\n## Second\n\nMore\n");
        let doc = state.active_reader().expect("parsed");
        let anchor = ScrollAnchor { id: doc.headings[1].id.clone(), offset: 40.0 };
        state.begin_restore(&anchor);
        assert!(state.reading.pending.is_some());
        state.apply_pending_scroll(&mut Tx::default());
        assert!(state.reading.pending.is_none(), "the heading model was on screen");
    }

    #[test]
    fn a_scrolled_viewport_cancels_a_pending_restore() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# Top\n\n## Second\n\nMore\n");
        let doc = state.active_reader().expect("parsed");
        let anchor = ScrollAnchor { id: doc.headings[1].id.clone(), offset: 40.0 };
        state.begin_restore(&anchor);
        // The user (or a wheel) moved before the model was ready. Rune's report
        // says a hand moved it; that is what cancels the restore.
        state.reading.scroll.set(ScrollSnapshot { offset: 240.0, max: 1200.0, viewport: 700.0 });
        state.reading.scroll_signal.set(ScrollSignal { report: 1, by_hand: true });
        state.apply_pending_scroll(&mut Tx::default());
        assert!(state.reading.pending.is_none(), "a user scroll wins over the old place");
        assert!(!state.reading.restoring);
    }

    #[test]
    fn an_inherited_offset_does_not_cancel_a_pending_restore() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# Top\n\n## Second\n\nMore\n");
        let doc = state.active_reader().expect("parsed");
        let anchor = ScrollAnchor { id: doc.headings[1].id.clone(), offset: 40.0 };
        state.begin_restore(&anchor);
        // The new tab's first report can be the previous document's offset:
        // the article viewport keeps its state by key. That is layout, not a
        // hand, so the restore must still land.
        state.reading.scroll.set(ScrollSnapshot { offset: 240.0, max: 1200.0, viewport: 700.0 });
        state.reading.scroll_signal.set(ScrollSignal { report: 1, by_hand: false });
        state.apply_pending_scroll(&mut Tx::default());
        assert!(state.reading.pending.is_none(), "the inherited report is not a user scroll");
    }

    /// One headless frame of the window, as `--tree` sees it.
    fn draw(state: WindowState) -> Vec<rune::ElementInfo> {
        let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.elements()
    }

    #[test]
    fn a_footnote_link_lands_on_its_entry() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut source = String::from("A reference.[^1]\n\n");
        for index in 0..40 {
            source.push_str(&format!("Paragraph {index} fills the page so the note is below it.\n\n"));
        }
        source.push_str("[^1]: The note.\n");
        state.open_synthetic("Notes", &source);
        let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.update(|state: &mut WindowState, tx: &mut Tx| state.open_link("fn:1", tx));
        for _ in 0..8 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.reading.scroll.get().offset > 0.0, "the page moved to the footnote");
        let entry = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("fn-1"))
            .expect("the entry row");
        assert!(entry.visible[1] >= 0.0 && entry.visible[1] < 760.0, "the entry is in view: {:?}", entry.visible);
    }

    #[test]
    fn a_footnote_back_jump_reserves_the_visible_section_line() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut source = String::from("# Top\n\nIntro.\n\n## Section\n\n");
        for index in 0..3 {
            source.push_str(&format!("Filler {index} keeps the heading clear of the top band.\n\n"));
        }
        source.push_str("A reference.[^1]\n\n");
        for index in 0..40 {
            source.push_str(&format!("Paragraph {index} fills the page so the note is below it.\n\n"));
        }
        source.push_str("[^1]: The note.\n");
        state.open_synthetic("Notes", &source);
        state.left.set_open(false);
        state.right.set_open(false);
        if let Some(tab) = state.active_tab_mut() {
            tab.view.outline_hidden = true;
        }
        let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.poll = Some(|state: &mut WindowState, now, tx| state.poll(now, tx));
        runtime.frame(0.0);
        runtime.update(|_, tx| tx.scroll_to_bottom_instant(ARTICLE_SCROLL_KEY));
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.section_line.visible(), "the line is on screen at the note");

        // The backlink's target is far above: the instant key request lands the
        // reference's block at the reserve, not at the plain 24-point margin.
        runtime.update(|state: &mut WindowState, tx: &mut Tx| state.jump_to_footnote("1", true, tx));
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.section_line.visible(), "the line is back after the jump settles");
        let elements = runtime.elements();
        let viewport = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(ARTICLE_SCROLL_KEY))
            .expect("the article viewport");
        let line = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(crate::section::SECTION_LINE_KEY))
            .expect("the section line");
        let reference = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("fn:1"))
            .expect("the footnote reference link");
        let top = reference.rect[1] - viewport.rect[1];
        assert!(top >= line.rect[3] - 1.0, "O-11: the backlink lands below the line ({top} vs {})", line.rect[3]);
    }

    #[test]
    fn a_footnote_jump_lands_below_the_visible_section_line() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut source = String::from("# Top\n\nIntro.\n\n## Section\n\n");
        for index in 0..30 {
            source.push_str(&format!("Paragraph {index} with enough words to fill the reading column and scroll.\n\n"));
        }
        source.push_str("The reference.[^1]\n\n[^1]: The note.\n\n");
        // Keep the note away from the end so the instant jump can land it at
        // the inset instead of clamping to the document's maximum scroll.
        for index in 0..30 {
            source.push_str(&format!("Tail paragraph {index} keeps the note off the last page.\n\n"));
        }
        state.open_synthetic("Notes", &source);
        state.left.set_open(false);
        state.right.set_open(false);
        if let Some(tab) = state.active_tab_mut() {
            tab.view.outline_hidden = true;
        }
        let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.poll = Some(|state: &mut WindowState, now, tx| state.poll(now, tx));
        runtime.frame(0.0);
        runtime.update(|_, tx| tx.scroll_to_y(ARTICLE_SCROLL_KEY, 900.0));
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.section_line.visible(), "the line is on screen before the jump");

        runtime.update(|state: &mut WindowState, tx: &mut Tx| state.open_link("fn:1", tx));
        for _ in 0..30 {
            runtime.frame(1.0 / 60.0);
        }
        assert!(runtime.state.section_line.visible(), "the line is back after the jump settles");
        let elements = runtime.elements();
        let viewport = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(ARTICLE_SCROLL_KEY))
            .expect("the article viewport");
        let line = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(crate::section::SECTION_LINE_KEY))
            .expect("the section line");
        assert!(
            (line.rect[3] - crate::section::SECTION_LINE_HEIGHT).abs() < 0.5,
            "the reserve uses the drawn line's height: {} vs {}",
            line.rect[3],
            crate::section::SECTION_LINE_HEIGHT
        );
        let entry = elements.iter().find(|element| element.key.as_deref() == Some("fn-1")).expect("the entry row");
        let top = entry.rect[1] - viewport.rect[1];
        assert!(top >= line.rect[3] - 1.0, "O-11: the footnote lands below the line, at {top} points");
    }

    #[test]
    fn a_viewer_find_hit_over_a_formula_paints_its_box() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Math", "Before $x+y$ after.\n");
        // A selection across a formula prefills the find bar with its drawn
        // placeholder; that hit's source range covers the formula (OI-127).
        state.show_reader_find(&lmdv_md::OBJECT_CHAR.to_string());
        let tab = state.active_tab().expect("tab");
        assert_eq!(tab.view.reader_find.matches.len(), 1, "the formula is one hit");
        let elements = draw(state);
        let mark = elements.iter().find(|element| element.role == "mark").expect("the formula's paint");
        assert!(
            mark.rect[2] > 25.0 && mark.rect[3] < 16.0,
            "the formula's drawn box, not a text-height chip: {:?}",
            mark.rect
        );
    }

    #[test]
    fn a_viewer_find_hit_over_an_inline_image_paints_its_box() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("notes");
        std::fs::create_dir_all(&root).unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/img/test.png");
        std::fs::copy(fixture, root.join("dot.png")).unwrap();
        std::fs::write(root.join("note.md"), "Before ![dot](./dot.png) after.\n").unwrap();
        let mut state = window(&temp);
        // Headless waits for the decode, so the picture's size is stable within
        // the frame that first draws it.
        state.shared().set_headless();
        state.open_path(root.join("note.md"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.active_tab().and_then(|tab| tab.view.reader.as_ref()).is_none()
            && std::time::Instant::now() < deadline
        {
            state.poll(0.0, &mut Tx::default());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(state.active_tab().and_then(|tab| tab.view.reader.as_ref()).is_some(), "the page parsed");
        state.show_reader_find(&lmdv_md::OBJECT_CHAR.to_string());
        let tab = state.active_tab().expect("tab");
        assert_eq!(tab.view.reader_find.matches.len(), 1, "the picture is one hit");
        let elements = draw(state);
        let mark = elements.iter().find(|element| element.role == "mark").expect("the picture's paint");
        assert!(
            mark.rect[2] > 60.0 && mark.rect[3] > 30.0,
            "the picture's drawn box, not its alt text: {:?}",
            mark.rect
        );
    }

    #[test]
    fn a_footnote_jump_glides_only_when_its_target_is_on_screen() {
        let scroll = ScrollSnapshot { offset: 100.0, max: 2000.0, viewport: 700.0 };
        // On screen: the heading rule lands it 12 points below the viewport top.
        assert_eq!(footnote_glide(scroll, Some(120.0), 12.0), Some(208.0));
        assert_eq!(footnote_glide(scroll, Some(0.0), 12.0), Some(88.0));
        // Out of view: an instant key request instead of a glide across the page.
        assert_eq!(footnote_glide(scroll, Some(-40.0), 12.0), None);
        assert_eq!(footnote_glide(scroll, Some(700.0), 12.0), None);
        assert_eq!(footnote_glide(scroll, None, 12.0), None);
        // A clamped destination never asks for a negative offset.
        assert_eq!(
            footnote_glide(ScrollSnapshot { offset: 0.0, max: 2000.0, viewport: 700.0 }, Some(5.0), 12.0),
            Some(0.0)
        );
    }

    #[test]
    fn a_footnote_jump_uses_the_measured_entry_and_reference() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic(
            "Note",
            "Text[^1]

[^1]: The note.
",
        );
        state.set_footnote_tops(vec![MeasuredFootnote {
            label: "1".to_owned(),
            entry: Some(320.0),
            reference: Some(("b0".to_owned(), -80.0)),
        }]);
        assert_eq!(state.footnote_target("1", false), Some(Some(320.0)));
        assert_eq!(state.footnote_target("1", true), Some(Some(-80.0)));
        assert_eq!(state.footnote_target("gone", false), None);
        assert_eq!(state.footnote_target_key("1", true).as_deref(), Some("b0"), "the block is the instant target");
        assert_eq!(state.footnote_target_key("1", false).as_deref(), Some("fn-1"), "an entry is keyed by its row");
    }

    #[test]
    fn a_top_restore_is_a_request_not_a_trusted_fresh_viewport() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# Top\n\nBody\n");
        state.begin_restore(&ScrollAnchor::top());
        // A tab without a remembered place still has to reset a viewport that
        // kept the last document's offset.
        state.reading.scroll.set(ScrollSnapshot { offset: 240.0, max: 1200.0, viewport: 700.0 });
        state.apply_pending_scroll(&mut Tx::default());
        assert!(state.reading.pending.is_none(), "the top is applied as soon as the reader is ready");
        assert!(!state.reading.restoring);
    }
}
