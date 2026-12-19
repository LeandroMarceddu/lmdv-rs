//! The reading find bar and its paint-only highlights (R-10, R-16–R-19).
//!
//! Matching runs over the model rather than the drawn tree: every drawn inline
//! text ([`lmdv_md::Inline::text`]) is searched in reading order and each hit is
//! mapped back through [`lmdv_md::SourceMap`] to the document source, so `**`
//! markers, link destinations and code fences never match while code spans do.
//! Code-block bodies are searched through the same line map the renderer uses
//! for their highlights. The search also reaches surface text that has no
//! inline run of its own: front-matter keys and values, generated TOC labels,
//! custom callout titles, inline and display math TeX, Mermaid source, and raw
//! HTML source/content. Every hit is mapped back to source bytes. Matching is
//! case-insensitive by default with literal, whole-word, case-sensitive and
//! regex options; regex and whole-word patterns can span styled runs of one
//! inline block, and zero-length regex matches are skipped. Accent folding is
//! not performed.
//!
//! The state is per tab ([`ReaderFind`] lives in [`crate::window::TabView`]), so
//! a query, its hits and the current index survive tab switches (T-26). Entering
//! edit mode closes it (E-01); the editor keeps its own find bar (E-20/E-21).
//!
//! Every match is a [`HighlightKind::Find`] paint at its own index, the current
//! match is also a [`HighlightKind::Current`] one right after them, and the
//! `--line` flash is a [`HighlightKind::Line`] entry last. The renderer paints
//! the strongest kind once per segment, so the current hit's painted key is the
//! appended `Current` entry's index (`matches.len() + current`); the reveal uses
//! that with `Tx::scroll_into_view` instead of a line-height estimate
//! (OI-081/OI-084).
//!
//! R-19's centre/reveal decision reads the **painted** highlight boxes through
//! [`Tx::read_highlights_after_layout`]: a post-layout batched read of the
//! current hit's `top()`/`bottom()` in the article viewport, plus its window
//! rect for an inner table/code/math scroller's horizontal centre. Until such a
//! box is mounted (the first frame of a query) the old block-proxy band in
//! [`publish_band`] is the fallback, answered by one probe after the next frame.

use std::cell::{Cell, RefCell};
use std::ops::Range;

use lmdv_core::TabId;
use lmdv_edit::{FindOptions, find as find_text, find_error as find_regex_error};
use lmdv_md::{Block, Callout, FmValue, FrontMatter, Inline, MdDoc};
use lmdv_render::{Highlight, HighlightKind, highlight_key};
use rune::{HighlightLayout, HighlightLayoutBatch, Key, KeyEvent, TextEdit, Tx};

use crate::window::{Mode, Tab, WindowState};

/// The viewer find query field's key.
pub const READER_FIND_QUERY_KEY: &str = "reader-find-query";
/// The prefill's character cap (R-17).
pub const READER_FIND_PREFILL_MAX: usize = 100;
/// The top band a revealed match should be clear of, in points (R-19).
///
/// The original computes `max(60, find-bar bottom + 8)`: the floating bar sits
/// 10 points down and is about 38 points tall, so the band is 60. When the
/// section line shows, the bar steps below it and the band grows by the line's
/// height in [`WindowState::find_top_band`]. The notice bar takes flow space
/// below the article here, so it can never cover a match.
pub const READER_FIND_BAND: f32 = 60.0;
/// The distance from the viewport's bottom edge that also centres a match
/// (R-19's fixed 60 points).
pub const READER_FIND_BOTTOM_BAND: f32 = 60.0;
/// How long a reveal waits for the frame after it to measure the match's block.
pub const FIND_PROBE_SECONDS: f64 = 0.5;

/// A measured vertical span relative to the article viewport's top.
///
/// On the find path this is the current hit's *painted* box: R-19 decides from
/// [`HighlightLayout::top`]/[`HighlightLayout::bottom`], the union of every line
/// a wrapped match paints. The block-proxy span from [`publish_band`] is kept
/// only as the fallback for a frame where no highlight is mounted; a block
/// fully inside both bands guarantees its hit is too, but a block reaching into
/// a band can only approximate the hit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FindBand {
    /// The painted hit's (or the fallback block's) top below the viewport's top.
    pub top: f32,
    /// Its bottom likewise.
    pub bottom: f32,
}

impl FindBand {
    /// The union of a painted hit's lines, as the reveal decision sees it.
    pub(crate) fn from_hit(hit: &HighlightLayout) -> Self {
        Self { top: hit.top(), bottom: hit.bottom() }
    }
}

/// The inner horizontal scroller the current hit can move, with the key path
/// the view actually mounted (a table adds a `table-block-{bN}` wrapper).
///
/// Only its unscrolled x and width are needed; vertical scrolling never
/// changes them, so the view projects them with `Cx::layout_with` instead of
/// reading a rect that moves with every scroll frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FindScrollRect {
    pub(crate) key: String,
    pub(crate) x: f32,
    pub(crate) width: f32,
}

/// How a find step reveals its match (R-19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindReveal {
    /// Reveal minimally: the match is already clear of both bands, so only a
    /// horizontally scrolled table/code block moves.
    IntoView,
    /// Centre the match: it is near the top band or the bottom edge.
    Center,
}

/// R-19's band decision for one measured block.
///
/// `viewport` is the article viewport's height. Without a measurement (the
/// first frame of a document, or a block the renderer has not mounted) the
/// minimal reveal is the safe choice; the caller then probes once for the
/// measured band.
pub fn find_reveal(band: Option<FindBand>, viewport: f32, top_band: f32, bottom_band: f32) -> FindReveal {
    if viewport <= 0.0 {
        return FindReveal::IntoView;
    }
    let Some(band) = band else { return FindReveal::IntoView };
    if !band.top.is_finite() || !band.bottom.is_finite() {
        return FindReveal::IntoView;
    }
    if band.top >= top_band && band.bottom <= viewport - bottom_band {
        FindReveal::IntoView
    } else {
        FindReveal::Center
    }
}

/// A reveal whose post-frame band still has to be checked once.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FindProbe {
    /// The highlight key the reveal asked for.
    pub(crate) key: String,
    /// Frames to let the page and its measurement catch up with the reveal.
    pub(crate) wait: u8,
    /// Clock time after which the probe is dropped unanswered.
    pub(crate) deadline: f64,
}

/// Per-tab reading find state: the bar, its query, the source ranges of the
/// hits in drawn order and the current hit.
#[derive(Clone, Debug, Default)]
pub struct ReaderFind {
    /// The floating bar is showing.
    pub open: bool,
    /// The input's text, as the text field binds it.
    pub query: TextEdit,
    /// Match whole words with the editor's word-boundary rule.
    pub whole_word: bool,
    /// Match case exactly; false folds case like R-18.
    pub case_sensitive: bool,
    /// Treat the query as a regular expression (OI-246), with the editor's
    /// compile options and error message.
    pub regex: bool,
    /// The regex compile error shown beside the query instead of a count.
    pub error: Option<String>,
    /// Source byte ranges of the hits, in document (drawn) order.
    pub matches: Vec<Range<usize>>,
    /// Index into [`ReaderFind::matches`]; 0 when there are none.
    pub current: usize,
    /// The reader revision the ranges were computed from, so a reparse or
    /// reload unexpectedly landing while the bar is open recomputes them.
    pub(crate) revision: Option<u64>,
    /// The current hit's owning block, as the last frame measured it (R-19):
    /// the fallback when no painted highlight is mounted yet.
    pub(crate) band: Cell<Option<FindBand>>,
    /// The inner horizontal scroller's key and window rect, published by the
    /// reader view for the find path's exact horizontal centre (R-19).
    pub(crate) block_scroll: RefCell<Option<FindScrollRect>>,
    /// That scroller's x offset, read from the element tree with the reveal.
    pub(crate) inner_scroll_x: Cell<Option<f32>>,
    /// A reveal waiting for the next frame's measurement (R-19).
    pub(crate) probe: Option<FindProbe>,
    /// Generated by each queued post-layout read; a late answer from an older
    /// query or step must not move the page.
    pub(crate) reveal_seq: u64,
}

impl ReaderFind {
    /// The find options the matcher uses (OI-246).
    pub fn options(&self) -> FindOptions {
        FindOptions { case_sensitive: self.case_sensitive, whole_word: self.whole_word, regex: self.regex }
    }

    /// Closes the bar and forgets its hits; the query, options and any error
    /// stay for the next open.
    pub fn close(&mut self) {
        self.open = false;
        self.matches.clear();
        self.current = 0;
        self.revision = None;
        self.band.set(None);
        self.block_scroll.borrow_mut().take();
        self.inner_scroll_x.set(None);
        self.probe = None;
    }

    /// `current/total`, or `0/0` with no hits (R-18).
    pub fn counter(&self) -> String {
        if self.matches.is_empty() { "0/0".to_owned() } else { format!("{}/{}", self.current + 1, self.matches.len()) }
    }

    /// The current hit's source range.
    pub fn current_match(&self) -> Option<&Range<usize>> {
        self.matches.get(self.current)
    }

    /// Steps `delta` hits, wrapping at either end. False with no hits.
    pub fn step(&mut self, delta: isize) -> bool {
        let total = self.matches.len();
        if total == 0 {
            return false;
        }
        let current = self.current.min(total - 1) as isize;
        self.current = (current + delta).rem_euclid(total as isize) as usize;
        true
    }

    /// Recomputes the hits for the input's current text, selecting the first.
    fn refresh(&mut self, doc: &MdDoc) {
        self.recompute(doc);
        self.current = 0;
    }

    /// Recomputes the hits but keeps the current index where it can, for a
    /// reparse that landed while the bar was open.
    fn refresh_keep_current(&mut self, doc: &MdDoc) {
        self.recompute(doc);
        if self.current >= self.matches.len() {
            self.current = 0;
        }
    }

    /// Recomputes the error and hit ranges from the current query and options.
    fn recompute(&mut self, doc: &MdDoc) {
        let options = self.options();
        self.error = find_regex_error(&self.query.text, &options);
        self.matches =
            if self.error.is_some() { Vec::new() } else { find_in_document_with(doc, &self.query.text, &options) };
    }

    /// Sets the query and recomputes the hits from the first one.
    pub fn set_query(&mut self, doc: &MdDoc, query: &str) {
        if self.query.text != query {
            self.query.replace_text(query.to_owned());
        }
        self.refresh(doc);
    }
}

impl WindowState {
    /// The `on_edit` accessor for the reading find query.
    pub(crate) fn active_reader_find_edit(&mut self) -> &mut TextEdit {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            return &mut tab.view.reader_find.query;
        }
        &mut self.editor.scratch
    }

    /// `Ctrl+F` in the reading view: opens the bar, prefills from the article
    /// selection, selects the input and reveals the first hit (R-16/R-17).
    ///
    /// The selection is used exactly as selected (one line, trimmed, no
    /// newlines); a non-collapsed selection that trims to nothing prefills an
    /// empty query instead of leaving the previous query's hits in place.
    pub(crate) fn open_reader_find(&mut self, tx: &mut Tx) {
        let Some(tab) = self.active_tab() else { return };
        if tab.view.mode != Mode::Viewer {
            return;
        }
        let Some(model) = tab.view.reader.clone() else { return };
        let prefill = tx
            .text_selection()
            .filter(|selection| selection.texts().iter().any(|text| selection_in_article(text.path())))
            .map(|selection| reader_find_prefill(selection.text()));
        let Some(tab) = self.active_tab_mut() else { return };
        let find = &mut tab.view.reader_find;
        find.open = true;
        match prefill {
            Some(query) => find.set_query(&model, &query),
            None => find.refresh(&model),
        }
        find.revision = Some(model.revision);
        let length = find.query.text.len();
        find.query.set_selection(0, length);
        tx.focus(READER_FIND_QUERY_KEY, false);
        self.reveal_reader_current(tx);
    }

    /// Shows the bar with `query`, for a headless scene or the folder search
    /// that hands its query over. No focus request.
    pub(crate) fn show_reader_find(&mut self, query: &str) {
        let Some(index) = self.active_tab().filter(|tab| tab.view.mode == Mode::Viewer).map(|_| self.active) else {
            return;
        };
        self.fill_reader_find(index, query);
    }

    /// The preview block menu's **Find in document** (R-17): closes the menu and
    /// opens the reading find bar through the same path `Ctrl+F` uses, so a
    /// selection made before the right-click becomes the query and the field
    /// takes the keyboard.
    pub(crate) fn find_in_document_from_block_menu(&mut self, tx: &mut Tx) {
        self.close_block_menu();
        self.open_reader_find(tx);
    }

    /// Fills `tab`'s reading find bar with `query` (F-16): a folder-search
    /// result carries its query into the document it opened.
    ///
    /// The bar opens and its hits are computed against whatever model the tab
    /// has; a load still in flight fills them when its parse lands. Focus and
    /// the reveal happen only when that tab is the one in front, so a Ctrl+click
    /// background tab never takes the keyboard.
    pub(crate) fn prefill_reader_find(&mut self, tab: TabId, query: &str, focus: bool, tx: &mut Tx) -> bool {
        if query.is_empty() {
            return false;
        }
        let Some(index) = self.tabs.iter().position(|found| found.id == tab) else { return false };
        if self.tabs[index].is_start() || self.tabs[index].view.mode != Mode::Viewer {
            return false;
        }
        self.fill_reader_find(index, query);
        if self.active != index {
            return true;
        }
        self.reveal_reader_current_at(index, tx);
        if focus {
            let length = self.tabs[index].view.reader_find.query.text.len();
            self.tabs[index].view.reader_find.query.set_selection(0, length);
            tx.focus(READER_FIND_QUERY_KEY, false);
        }
        true
    }

    /// Fills the bar at `index` and recomputes its hits when the model is there.
    fn fill_reader_find(&mut self, index: usize, query: &str) {
        let Some(tab) = self.tabs.get_mut(index) else { return };
        tab.view.reader_find.open = true;
        if tab.view.reader_find.query.text != query {
            tab.view.reader_find.query.replace_text(query);
        }
        match tab.view.reader.clone() {
            Some(model) => {
                tab.view.reader_find.set_query(&model, query);
                tab.view.reader_find.revision = Some(model.revision);
            }
            None => {
                tab.view.reader_find.matches.clear();
                tab.view.reader_find.current = 0;
                tab.view.reader_find.revision = None;
            }
        }
    }

    /// Closes the bar, drops its hits and returns the keyboard to the article.
    pub(crate) fn close_reader_find(&mut self, tx: &mut Tx) {
        if let Some(tab) = self.active_tab_mut() {
            tab.view.reader_find.close();
        }
        tx.blur();
    }

    /// The query field changed: recompute and reveal the first hit.
    pub(crate) fn reader_find_changed(&mut self, tx: &mut Tx) {
        let Some(model) = self.active_reader() else { return };
        let Some(tab) = self.active_tab_mut() else { return };
        let find = &mut tab.view.reader_find;
        find.refresh(&model);
        find.revision = Some(model.revision);
        self.reveal_reader_current(tx);
    }

    /// Toggles case-sensitive matching in the reading find bar.
    pub(crate) fn toggle_reader_find_case(&mut self, tx: &mut Tx) -> bool {
        self.toggle_reader_find_option(ReaderFindOption::CaseSensitive, tx)
    }

    /// Toggles whole-word matching in the reading find bar (OI-246).
    pub(crate) fn toggle_reader_find_whole_word(&mut self, tx: &mut Tx) -> bool {
        self.toggle_reader_find_option(ReaderFindOption::WholeWord, tx)
    }

    /// Toggles regular-expression matching in the reading find bar (OI-246).
    pub(crate) fn toggle_reader_find_regex(&mut self, tx: &mut Tx) -> bool {
        self.toggle_reader_find_option(ReaderFindOption::Regex, tx)
    }

    fn toggle_reader_find_option(&mut self, option: ReaderFindOption, tx: &mut Tx) -> bool {
        let Some(tab) = self.active_tab() else { return false };
        if tab.view.mode != Mode::Viewer || !tab.view.reader_find.open {
            return false;
        }
        let Some(model) = self.active_reader() else { return false };
        let Some(tab) = self.active_tab_mut() else { return false };
        let find = &mut tab.view.reader_find;
        match option {
            ReaderFindOption::CaseSensitive => find.case_sensitive = !find.case_sensitive,
            ReaderFindOption::WholeWord => find.whole_word = !find.whole_word,
            ReaderFindOption::Regex => find.regex = !find.regex,
        }
        find.refresh(&model);
        find.revision = Some(model.revision);
        self.reveal_reader_current(tx);
        true
    }

    /// `Enter` in the query field, the bar's next button and `n`.
    pub(crate) fn reader_find_next(&mut self, tx: &mut Tx) -> bool {
        let Some(tab) = self.active_tab_mut() else { return false };
        if !tab.view.reader_find.open || !tab.view.reader_find.step(1) {
            return false;
        }
        self.reveal_reader_current(tx);
        true
    }

    /// `Shift+Enter` in the query field, the bar's previous button and `N`.
    pub(crate) fn reader_find_prev(&mut self, tx: &mut Tx) -> bool {
        let Some(tab) = self.active_tab_mut() else { return false };
        if !tab.view.reader_find.open || !tab.view.reader_find.step(-1) {
            return false;
        }
        self.reveal_reader_current(tx);
        true
    }

    /// The query field's keys before the text field: Esc closes, Enter and
    /// Shift+Enter step, F3/Shift+F3 step and `Ctrl+F` reselects the query
    /// (R-16/R-18).
    pub(crate) fn reader_find_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        match event.key {
            Key::Escape => {
                self.close_reader_find(tx);
                return true;
            }
            Key::Enter | Key::Function(3) => {
                if event.mods.shift {
                    self.reader_find_prev(tx);
                } else {
                    self.reader_find_next(tx);
                }
                return true;
            }
            _ => {}
        }
        if event.is_command('f') && !event.mods.alt && !event.mods.shift {
            self.open_reader_find(tx);
            return true;
        }
        false
    }

    /// Reading-view keys that belong to the find bar even when the input does
    /// not hold the focus: Esc closes it and `n`/`N` step it (R-10). Nothing
    /// happens without an open bar.
    ///
    /// R-26/X-03 rides the same viewer context: `Ctrl+C` over an article
    /// selection copies the selected blocks as rich text with the selection as
    /// its plain form. No selection, an editing tab or a modal keeps Rune's own
    /// copy (or nothing).
    pub(crate) fn viewer_context_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        // R-11: the keys overlay is modal. `app::on_key` handled the keys that
        // close it; every other chord stops here, before a window command. It
        // applies on every tab kind and mode: the overlay opens over the start
        // page and the editor too.
        if crate::reader::help_overlay_holds_keys(self, event) {
            return true;
        }
        if self.active_tab().is_none_or(|tab| tab.view.mode != Mode::Viewer) {
            return false;
        }
        if is_plain_copy(event) && self.reader_copy_context() && self.copy_article_selection(tx) {
            return true;
        }
        if !self.active_tab().is_some_and(|tab| tab.view.reader_find.open) {
            return false;
        }
        if event.key == Key::Escape {
            self.close_reader_find(tx);
            return true;
        }
        if !self.reader_copy_context() {
            return false;
        }
        match bare_n(event) {
            Some(true) => {
                self.reader_find_next(tx);
                true
            }
            Some(false) => {
                self.reader_find_prev(tx);
                true
            }
            None => false,
        }
    }

    /// Whether the reader is the surface taking keys: no prompt, dialog, menu,
    /// palette, preview or lightbox in front.
    fn reader_copy_context(&self) -> bool {
        !(self.prompt().is_some()
            || self.help_view().is_some()
            || self.share.menu_open
            || self.palette_is_open()
            || self.settings_is_open()
            || self.table_preview().is_some()
            || self.lightbox.is_some()
            || self.block_menu().is_some()
            || self.browser_menu().is_some()
            || self.tab_menu().is_some())
    }

    /// Copies the current article selection as rich text (R-26/X-03).
    ///
    /// The HTML is built on the rich-copy worker from the top-level blocks the
    /// selection touches; the clipboard also carries the selection exactly as
    /// drawn. A selection that maps to no source block (the front matter card),
    /// or to a source range the exporter has no block for (the generated TOC),
    /// falls back to plain text. False when there is no non-empty article
    /// selection, so Rune's own copy path stays untouched.
    pub(crate) fn copy_article_selection(&mut self, tx: &mut Tx) -> bool {
        let Some(selection) = tx.text_selection().cloned() else { return false };
        if !selection.texts().iter().any(|text| selection_in_article(text.path())) {
            return false;
        }
        let plain = selection.text().to_owned();
        if plain.trim().is_empty() {
            return false;
        }
        let blocks = self.active_reader().and_then(|model| selected_source_range(&model, &selection));
        match blocks {
            // A mapped selection starts the rich job; the worker's answer writes
            // both clipboard forms (or the plain fallback when it has no block).
            Some(blocks) => self.start_rich_selection_copy(plain, blocks),
            // Drawn outside any source block (the front-matter card): plain only.
            None => tx.copy(plain),
        }
        true
    }

    /// The paint-only highlights for one tab's article, in the order the
    /// renderer keys them: every find hit as [`HighlightKind::Find`], the
    /// current hit as [`HighlightKind::Current`], the `--line` flash
    /// (OI-043/OI-084) and last the heading a jump landed on
    /// ([`HighlightKind::Landing`], O-10/A-15).
    ///
    /// The find hits come first so [`highlight_key(i)`] names hit `i` exactly;
    /// every later entry can never shift a find key.
    pub(crate) fn reader_highlights(&self, tab: &Tab) -> Vec<Highlight> {
        let mut out = Vec::new();
        if tab.view.mode == Mode::Viewer && tab.view.reader_find.open {
            let find = &tab.view.reader_find;
            for range in &find.matches {
                out.push(Highlight::new(range.clone(), HighlightKind::Find));
            }
            if let Some(range) = find.current_match() {
                out.push(Highlight::new(range.clone(), HighlightKind::Current));
            }
        }
        if let Some(flash) = &self.reading.line_flash
            && tab.document_id() == Some(flash.doc)
            && !flash.range.is_empty()
        {
            out.push(Highlight::new(flash.range.clone(), HighlightKind::Line));
        }
        // O-10/A-15: the heading a jump landed on, a static 1.2 s accent band.
        // Its entry comes last, after every find key, so it can never shift one.
        if let Some(flash) = &self.reading.landing_flash
            && tab.view.mode == Mode::Viewer
            && tab.document_id() == Some(flash.doc)
            && !flash.range.is_empty()
        {
            out.push(Highlight::new(flash.range.clone(), HighlightKind::Landing));
        }
        out
    }

    /// The `hl-{index}` key of the current hit, for `Tx::scroll_into_view`.
    ///
    /// [`Self::reader_highlights`] lists every hit as `Find` first and then the
    /// current hit again as `Current`. The renderer's overlap pass keeps one
    /// paint per drawn segment and the stronger `Current` wins, so the painted
    /// key of the current hit is the appended entry's index
    /// (`matches.len() + current`), not the `Find` entry it covers.
    pub(crate) fn reader_find_scroll_key(&self, tab: &Tab) -> Option<String> {
        if tab.view.mode != Mode::Viewer || !tab.view.reader_find.open {
            return None;
        }
        let find = &tab.view.reader_find;
        find.current_match()?;
        Some(highlight_key(find.matches.len() + find.current))
    }

    /// Recomputes an open tab's hits when its reader revision changes under it
    /// (a reload, a task tick, an edit in another window), and answers a reveal
    /// probe once the page has measured it. True on a change.
    pub(crate) fn poll_reader_find(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        let Some(tab) = self.active_tab() else { return false };
        if tab.view.mode != Mode::Viewer || !tab.view.reader_find.open {
            return false;
        }
        let Some(model) = tab.view.reader.clone() else { return false };
        if tab.view.reader_find.revision != Some(model.revision) {
            let Some(tab) = self.active_tab_mut() else { return false };
            tab.view.reader_find.refresh_keep_current(&model);
            tab.view.reader_find.revision = Some(model.revision);
            changed = true;
        }
        // R-19: the first reveal could not measure its hit, so the frame after
        // it decides whether the hit still sits in a band and must be centred.
        let Some(probe) = self.active_tab().and_then(|tab| tab.view.reader_find.probe.clone()) else {
            return changed;
        };
        if now >= probe.deadline {
            if let Some(tab) = self.active_tab_mut() {
                tab.view.reader_find.probe = None;
            }
            return changed;
        }
        if probe.wait > 0 {
            if let Some(tab) = self.active_tab_mut()
                && let Some(probe) = tab.view.reader_find.probe.as_mut()
            {
                probe.wait -= 1;
            }
            // One more frame lets the view measure the page the reveal made.
            tx.wake_at(now + 0.05);
            return true;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.view.reader_find.probe = None;
        }
        // The extra frame has given the hit a painted box: decide from it, not
        // from the block proxy that answered the first frame. This is the same
        // two-step read a fresh reveal uses, without arming another probe.
        self.queue_find_hit_read(self.active, probe.key, false, tx);
        changed
    }

    /// The top band a revealed find hit must clear (R-19).
    ///
    /// [`READER_FIND_BAND`] is the floating bar's 60 points; the bar steps below
    /// the section line while it shows, so the line's height joins the band.
    /// A notice takes flow space below the article and never covers it.
    pub(crate) fn find_top_band(&self) -> f32 {
        READER_FIND_BAND + if self.section_line.visible() { crate::section::SECTION_LINE_HEIGHT } else { 0.0 }
    }

    /// Issues the reveal for the current hit (R-19).
    ///
    /// A post-layout batched read supplies the painted highlight boxes: the
    /// current hit's union of lines decides centre versus minimal reveal, and
    /// its window rect centres an inner table/code/math scroller horizontally.
    /// A first frame without a painted box takes the old block-proxy reveal and
    /// arms one probe, answered by [`Self::poll_reader_find`] a frame later.
    fn reveal_reader_current(&mut self, tx: &mut Tx) {
        self.reveal_reader_current_at(self.active, tx);
    }

    fn reveal_reader_current_at(&mut self, index: usize, tx: &mut Tx) {
        let Some(key) = self.tabs.get(index).and_then(|tab| self.reader_find_scroll_key(tab)) else { return };
        self.queue_find_hit_read(index, key, true, tx);
    }

    /// Queues the two reads that make one find reveal: the inner scroller's
    /// current x offset from the presented elements, and the painted hit boxes
    /// after this frame's commit/layout/scroll. Both callbacks carry their own
    /// key and tab id, so a step or a tab switch cannot make a late answer act
    /// on a different hit.
    fn queue_find_hit_read(&mut self, index: usize, key: String, arm_probe: bool, tx: &mut Tx) {
        let Some(tab) = self.tabs.get(index) else { return };
        let tab_id = tab.id;
        let block = find_block_key(tab);
        let seq = if let Some(tab) = self.tabs.get_mut(index) {
            let find = &mut tab.view.reader_find;
            find.inner_scroll_x.set(None);
            find.reveal_seq = find.reveal_seq.wrapping_add(1);
            find.reveal_seq
        } else {
            return;
        };
        if let Some(block) = block {
            tx.read_elements::<WindowState>(move |state, elements, _| {
                let x = inner_scroll_x(&block, elements);
                if let Some(tab) = state.tabs.iter().find(|tab| tab.id == tab_id) {
                    tab.view.reader_find.inner_scroll_x.set(Some(x));
                }
            });
        }
        tx.read_highlights_after_layout(
            crate::reader::ARTICLE_SCROLL_KEY,
            [key.clone()],
            move |state: &mut WindowState, batch, tx| {
                state.apply_find_hit(tab_id, seq, key, batch, arm_probe, tx);
            },
        );
    }

    /// Applies one post-layout batch of painted find boxes (R-19).
    ///
    /// `key` is the current hit's paint key. An unmounted hit still takes the
    /// old block-proxy path, including its one-frame probe.
    pub(crate) fn apply_find_hit(
        &mut self,
        tab_id: TabId,
        seq: u64,
        key: String,
        batch: HighlightLayoutBatch,
        arm_probe: bool,
        tx: &mut Tx,
    ) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == tab_id) else { return };
        if self.tabs[index].view.mode != Mode::Viewer
            || !self.tabs[index].view.reader_find.open
            || self.tabs[index].view.reader_find.reveal_seq != seq
        {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.view.reader_find.probe = None;
        }
        let viewport = batch.viewport_rect.map_or(self.reading.scroll.get().viewport, |rect| rect[3]);
        let top = self.find_top_band();
        let Some(hit) = batch.highlights.first().and_then(|hit| hit.as_ref()) else {
            self.reveal_from_band(index, key, arm_probe, tx);
            return;
        };
        let band = FindBand::from_hit(hit);
        match find_reveal(Some(band), viewport, top, READER_FIND_BOTTOM_BAND) {
            FindReveal::Center => {
                // Exact centre of the painted box in scroll-content coordinates,
                // clamped like `Tx::scroll_to_y` itself clamps.
                let centre = batch.scroll_offset[1] + band.top + (band.bottom - band.top) / 2.0 - viewport / 2.0;
                tx.scroll_to_y(crate::reader::ARTICLE_SCROLL_KEY, centre.clamp(0.0, batch.scroll_max[1]));
            }
            FindReveal::IntoView => tx.scroll_into_view(key),
        }
        self.centre_find_horizontal(index, hit, tx);
    }

    /// Centres a painted hit inside the inner table/code/math scroller on the
    /// find path only (R-19). [`lmdv_render::HORIZONTAL_REVEAL_MARGIN`]
    /// and the renderer's `scroll_margin(40)` are untouched for every other
    /// reveal (links, focus, selection).
    fn centre_find_horizontal(&self, index: usize, hit: &HighlightLayout, tx: &mut Tx) {
        let Some(tab) = self.tabs.get(index) else { return };
        let find = &tab.view.reader_find;
        let (Some(scroll), Some(offset)) = (find.block_scroll.borrow().clone(), find.inner_scroll_x.get()) else {
            return;
        };
        // `window_rect` is the union of the hit's painted lines. Adding the
        // scroller's x offset recovers the hit's unscrolled content x; centring
        // that in the viewport is exact even when `scroll_into_view` would only
        // have cleared the 40 pt margin.
        let content = hit.window_rect[0] - scroll.x + offset;
        let x = content + hit.window_rect[2] / 2.0 - scroll.width / 2.0;
        tx.scroll_to_x(scroll.key, x);
    }

    /// The old block-proxy reveal, kept for a frame with no painted hit.
    fn reveal_from_band(&mut self, index: usize, key: String, arm_probe: bool, tx: &mut Tx) {
        let scroll = self.reading.scroll.get();
        // The stored fallback band is in document space (computed with
        // `Cx::layout`, which scrolling does not move); shift it by the
        // current scroll offset so the decision stays right after a scroll
        // that never re-ran the view.
        let band = self
            .tabs
            .get(index)
            .and_then(|tab| tab.view.reader_find.band.get())
            .map(|band| FindBand { top: band.top - scroll.offset, bottom: band.bottom - scroll.offset });
        let viewport = scroll.viewport;
        let top = self.find_top_band();
        if find_reveal(band, viewport, top, READER_FIND_BOTTOM_BAND) == FindReveal::Center {
            tx.scroll_center(key.clone());
        } else {
            tx.scroll_into_view(key.clone());
        }
        if arm_probe {
            // Measure once after the reveal: a band taken before a query
            // change belongs to another hit, and a first frame has none.
            let armed = tx.clock();
            if let Some(tab) = self.tabs.get_mut(index) {
                tab.view.reader_find.probe = Some(FindProbe { key, wait: 1, deadline: armed + FIND_PROBE_SECONDS });
            }
            tx.wake_at(armed + 0.05);
        }
    }
}

/// The current hit's owning block key, from its source range through the model.
fn find_block_key(tab: &Tab) -> Option<String> {
    let find = &tab.view.reader_find;
    if !find.open {
        return None;
    }
    let range = find.current_match()?;
    let model = tab.view.reader.as_ref()?;
    let index = model.block_index_at(range.start)?;
    model.block_key(index).map(str::to_owned)
}

/// A descendant's `ElementInfo::scrolled[0]` is its horizontal scroller's x
/// offset (the amount its rect sits left of its unscrolled place). Pick the
/// largest one inside the block's `.../scroll/...` subtree; the scroller itself
/// reports zero, and the wrapper key differs for tables and code blocks.
fn inner_scroll_x(block: &str, elements: &[rune::ElementInfo]) -> f32 {
    let prefix = format!("{block}/");
    elements
        .iter()
        .filter(|element| element.path.contains(&prefix) && element.path.contains("/scroll/"))
        .map(|element| element.scrolled[0])
        .fold(0.0, |best, x| if x.abs() > best.abs() { x } else { best })
}

/// Publishes the current hit's owning block as R-19's fallback band.
///
/// Runs in the reader view while the bar is open. A post-layout
/// `WindowState::apply_find_hit` normally decides from the painted
/// highlight box; this block rect stands in only until that box is mounted.
/// The band is stored in unscrolled document space, relative to the article
/// viewport's top at offset zero (`Cx::layout` does not move on scroll), and
/// [`WindowState::reveal_from_band`] shifts it by the current scroll offset.
pub(crate) fn publish_band(cx: &rune::Cx<WindowState>, model: &MdDoc, tab: &Tab) {
    let find = &tab.view.reader_find;
    let band = find.open.then(|| find.current_match()).flatten().and_then(|range| {
        let index = model.block_index_at(range.start)?;
        let key = model.block_key(index)?;
        let rect = cx.layout(key)?;
        let viewport = cx.layout(crate::reader::ARTICLE_SCROLL_KEY)?;
        Some(FindBand { top: rect[1] - viewport[1], bottom: rect[1] + rect[3] - viewport[1] })
    });
    find.band.set(band);
}

/// Publishes the current hit's inner horizontal scroller (`bN/scroll`) for
/// R-19's exact horizontal centre (R-19).
///
/// The find handler reads the painted hit after layout; the scroller's
/// unscrolled x and width come from this frame's view alongside the fallback
/// band above, so the callback can turn the hit's window rect into a
/// scroll-content x. Only x/width are read: vertical scroll never changes
/// them and must not re-run the view.
pub(crate) fn publish_find_scroll(cx: &rune::Cx<WindowState>, model: &MdDoc, tab: &Tab) {
    let find = &tab.view.reader_find;
    let scroll = find.open.then(|| find.current_match()).flatten().and_then(|range| {
        let index = model.block_index_at(range.start)?;
        let key = model.block_key(index)?;
        // A table's wire wraps the renderer's `scroll` in `table-block-bN`;
        // code and display math mount it directly under the block.
        [format!("{key}/table-block-{key}/scroll"), format!("{key}/scroll")].into_iter().find_map(|path| {
            cx.layout_with(&path, |rect| [rect[0], rect[2]]).map(|[x, width]| FindScrollRect { key: path, x, width })
        })
    });
    find.block_scroll.replace(scroll);
}

/// Refreshes a tab's open find bar after a parse landed (`window::drive_parse`).
pub(crate) fn refresh_tab(tab: &mut Tab) {
    if !tab.view.reader_find.open {
        return;
    }
    let Some(model) = tab.view.reader.clone() else { return };
    tab.view.reader_find.refresh_keep_current(&model);
    tab.view.reader_find.revision = Some(model.revision);
}

/// Whether a selection text's path is inside the reader's article (R-17).
///
/// Rune reports a selection inside a text field as a text selection too; the
/// prefill comes from the article only, so a selection in the find bar, the
/// outline filter or a browser field is ignored. The article viewport's key is
/// in every path below it.
pub(crate) fn selection_in_article(path: &str) -> bool {
    path.split('/').any(|segment| segment == crate::reader::ARTICLE_SCROLL_KEY)
}

/// Whether `event` is `Ctrl+C`/`Cmd+C` with no extra modifier (R-26/X-03).
fn is_plain_copy(event: &KeyEvent) -> bool {
    event.is_command('c') && event.mods.primary() && !event.mods.shift && !event.mods.alt && !event.mods.logo
}

/// The source range of the top-level blocks a reader selection touches (X-03).
///
/// Every text element the renderer draws inside a top-level block carries that
/// block's `b{i}` key in its path, so the selection's own paths name the blocks
/// directly; the block's [`lmdv_md::BlockSpan::source`] gives its bytes. The
/// exporter then maps that range onto its own block list
/// (`lmdv_export::blocks_for_source`), which is not always the parser's order
/// (an opt-in TOC, split list blocks). A selection drawn outside any block —
/// the front matter card — yields `None` and the caller falls back to plain
/// text. `None` also for an empty selection.
///
/// The mapping is block-granular: a selection inside a list, table or footnote
/// body copies its whole top-level block, because the export fragment API
/// serializes whole blocks. A footnote body therefore copies every definition
/// in its one `FootnoteDefs` block.
pub fn selected_source_range(doc: &MdDoc, selection: &rune::TextSelection) -> Option<Range<usize>> {
    let mut range: Option<Range<usize>> = None;
    for text in selection.texts() {
        if !text.is_selected() || !selection_in_article(text.path()) {
            continue;
        }
        let Some(index) = text.path().split('/').find_map(|segment| block_index(doc, segment)) else { continue };
        let Some(span) = doc.block_spans.get(index) else { continue };
        range = Some(match range {
            Some(range) => range.start.min(span.source.start)..range.end.max(span.source.end),
            None => span.source.clone(),
        });
    }
    range
}

/// The block index a `b{i}` path segment names, when the document has it.
fn block_index(doc: &MdDoc, segment: &str) -> Option<usize> {
    let digits = segment.strip_prefix('b')?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let index: usize = digits.parse().ok()?;
    (index < doc.blocks.len()).then_some(index)
}

/// The selection as the reading find prefill (R-17).
///
/// The selection is used exactly as selected: no word expansion, no case
/// folding, no whitespace rewriting inside the line. It is trimmed at both
/// ends, reduced to its first line — a selection across several drawn texts
/// has no newlines left — and capped at [`READER_FIND_PREFILL_MAX`] characters.
/// A selection that trims to nothing yields an empty query.
pub fn reader_find_prefill(text: &str) -> String {
    text.trim().lines().next().unwrap_or_default().trim().chars().take(READER_FIND_PREFILL_MAX).collect()
}

/// Every case-insensitive occurrence of `query` in `doc`'s drawn text, as
/// source byte ranges in drawing order (R-18).
///
/// The search itself lives in the parser as [`MdDoc::find`] (OI-024), so the
/// reader, headless checks and any other consumer agree on the same hits.
/// This free function keeps the plain R-18 search; the reading bar calls
/// [`find_in_document_with`], which also reaches the extra source surfaces.
pub fn find_in_document(doc: &MdDoc, query: &str) -> Vec<Range<usize>> {
    doc.find(query)
}

/// [`find_in_document_with`] with the editor's whole-word, case-sensitive and
/// regex options (OI-246).
///
/// Every drawn inline text and code body maps back through its source map or
/// line map. With no options set the parser's [`MdDoc::find`] supplies the
/// plain drawn-text hits unchanged, so R-18 behaviour is identical; whole-word,
/// case-sensitive and regex hits use [`lmdv_edit::find`], the editor's matcher,
/// on each drawn run (regex and whole-word patterns can span styled runs of
/// one inline block). The search also covers front-matter keys and values,
/// generated TOC labels, custom callout titles, inline and display math TeX,
/// Mermaid source and raw HTML source/content, mapping every hit to source
/// bytes. A surface that cannot be located precisely falls back to its
/// enclosing block span, and a generated TOC label whose heading differs from
/// its drawn inline text falls back to that heading's block span. All hits are
/// returned sorted and de-duplicated in source order.
pub fn find_in_document_with(doc: &MdDoc, query: &str, options: &FindOptions) -> Vec<Range<usize>> {
    if query.is_empty() || find_regex_error(query, options).is_some() {
        return Vec::new();
    }
    let source = doc.source.as_ref();
    let plain_default = !options.case_sensitive && !options.whole_word && !options.regex;
    let mut out = Vec::new();
    if plain_default {
        out.extend(doc.find(query));
    }
    let include_inline = !plain_default;
    find_in_front_matter(doc, source, query, options, &mut out);
    for (index, block) in doc.blocks.iter().enumerate() {
        let span = doc.block_spans.get(index).map(|span| span.source.clone()).unwrap_or(0..source.len());
        find_in_block(doc, source, block, index, &span, true, include_inline, query, options, &mut out);
    }
    out.sort_by(|left, right| left.start.cmp(&right.start).then_with(|| left.end.cmp(&right.end)));
    out.dedup();
    out
}

/// Front-matter entries and keys, or the raw text of an invalid block.
///
/// Mirrors the renderer's front-matter source walk: keys and values map to
/// their exact bytes inside the source block, while an invalid block is drawn
/// verbatim so its raw span maps one to one.
fn find_in_front_matter(doc: &MdDoc, source: &str, query: &str, options: &FindOptions, out: &mut Vec<Range<usize>>) {
    let Some(front) = &doc.front_matter else { return };
    let Some(base) = front_matter_base(doc, source, front) else { return };
    if !front.valid {
        let end = base.saturating_add(front.raw.len()).min(source.len());
        if let Some(slice) = source.get(base..end) {
            push_ranges_in_slice(slice, base, query, options, out);
        }
        return;
    }
    let lines: Vec<&str> = front.raw.split('\n').collect();
    let mut offsets = Vec::with_capacity(lines.len());
    let mut at = base;
    for line in &lines {
        offsets.push(at);
        at = at.saturating_add(line.len()).saturating_add(1);
    }
    let mut entry = 0usize;
    let mut index = 0usize;
    while index < lines.len() && entry < front.entries.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            index += 1;
            continue;
        }
        let Some(colon) = line.find(':') else {
            index += 1;
            continue;
        };
        let key = line[..colon].trim_end();
        let key_start = offsets[index];
        let key_end = key_start.saturating_add(key.len()).min(source.len());
        if let Some(slice) = source.get(key_start..key_end) {
            push_ranges_in_slice(slice, key_start, query, options, out);
        }
        let rest = line[colon + 1..].trim();
        index += 1;
        let mut values: Vec<Range<usize>> = Vec::new();
        match front.entries.get(entry).map(|(_, value)| value) {
            Some(FmValue::List(items)) if rest.is_empty() || rest == "|" || rest == ">" => {
                let mut found = 0usize;
                while index < lines.len() && found < items.len() {
                    let item_line = lines[index];
                    let Some(item) = list_item_text(item_line) else { break };
                    let Some(dash) = item_line.find('-') else {
                        index += 1;
                        continue;
                    };
                    let from = dash + 1;
                    let Some(pos) = item_line.get(from..).and_then(|text| text.find(item)) else { break };
                    let start = offsets[index].saturating_add(from).saturating_add(pos);
                    values.push(start..start.saturating_add(item.len()));
                    found += 1;
                    index += 1;
                }
            }
            Some(FmValue::List(items)) => {
                let mut cursor = 0usize;
                for item in items {
                    let search_start = colon.saturating_add(1).saturating_add(cursor);
                    let Some(pos) = line.get(search_start..).and_then(|text| text.find(item.as_str())) else {
                        break;
                    };
                    let start = offsets[index - 1].saturating_add(search_start).saturating_add(pos);
                    values.push(start..start.saturating_add(item.len()));
                    cursor = cursor.saturating_add(pos).saturating_add(item.len());
                }
            }
            Some(FmValue::Scalar(value)) => {
                if !value.is_empty() {
                    let search_start = colon.saturating_add(1);
                    if let Some(pos) = line.get(search_start..).and_then(|text| text.find(value.as_str())) {
                        let start = offsets[index - 1].saturating_add(search_start).saturating_add(pos);
                        values.push(start..start.saturating_add(value.len()));
                    }
                }
            }
            None => break,
        }
        for range in values {
            let end = range.end.min(source.len());
            if let Some(slice) = source.get(range.start..end) {
                push_ranges_in_slice(slice, range.start, query, options, out);
            }
        }
        entry += 1;
    }
}

/// The front matter's source offset: its `raw` text starts on the line after
/// the opening fence. The fallback finds it in the head of the source before
/// the first block, as the renderer does.
fn front_matter_base(doc: &MdDoc, source: &str, front: &FrontMatter) -> Option<usize> {
    if front.raw.is_empty() {
        return None;
    }
    if let Some(base) = source.find('\n').map(|at| at.saturating_add(1))
        && base
            .checked_add(front.raw.len())
            .and_then(|end| source.get(base..end))
            .is_some_and(|slice| slice == front.raw.as_str())
    {
        return Some(base);
    }
    let head_end = doc.block_spans.first().map_or(source.len(), |span| span.source.start).min(source.len());
    let head = source.get(..head_end)?;
    let base = head.find(front.raw.as_str())?;
    (base < head_end).then_some(base)
}

/// The text after a `-` list marker, trimmed, when `line` is a list item.
fn list_item_text(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    if trimmed.len() == line.len() {
        return None;
    }
    let rest = trimmed.strip_prefix('-')?;
    Some(rest.trim_start_matches([' ', '\t']))
}

fn push_ranges_in_slice(slice: &str, offset: usize, query: &str, options: &FindOptions, out: &mut Vec<Range<usize>>) {
    for hit in find_text(slice, query, options) {
        let start = offset.saturating_add(hit.start);
        let end = offset.saturating_add(hit.end);
        if start < end {
            out.push(start..end);
        }
    }
}

/// One searches source surface: a drawn string and the byte range of the
/// document it was located in (exact or line-mapped).
#[derive(Clone, Debug)]
struct SurfaceSegment {
    /// Byte range in the searched surface string.
    text: Range<usize>,
    /// Matching source byte offset for `text.start`; the mapping is linear.
    source: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReaderFindOption {
    CaseSensitive,
    WholeWord,
    Regex,
}

/// Traverses one block, its nested blocks (`top_span` is the enclosing
/// top-level block's source range), and the extra non-inline surfaces.
///
/// `include_inline` is false for the plain no-option path because
/// [`MdDoc::find`] already supplied the drawn inline and code text there.
#[allow(clippy::too_many_arguments)]
fn find_in_block(
    doc: &MdDoc,
    source: &str,
    block: &Block,
    top_index: usize,
    top_span: &Range<usize>,
    top_level: bool,
    include_inline: bool,
    query: &str,
    options: &FindOptions,
    out: &mut Vec<Range<usize>>,
) {
    match block {
        Block::Para(inline) | Block::Heading { inline, .. } => {
            find_in_inline_surface(doc, inline, top_span, include_inline, query, options, out);
        }
        Block::Code { text, source: span, .. } => {
            if include_inline {
                for (drawn, mapped) in code_segments(source, text, span) {
                    let Some(slice) = text.get(drawn) else { continue };
                    for hit in find_text(slice, query, options) {
                        let start = mapped.start.saturating_add(hit.start);
                        let end = mapped.start.saturating_add(hit.end);
                        if start < end {
                            out.push(start..end);
                        }
                    }
                }
            }
        }
        Block::List { items, .. } => {
            for item in items {
                for child in item {
                    find_in_block(doc, source, child, top_index, top_span, false, include_inline, query, options, out);
                }
            }
        }
        Block::Quote { blocks, callout } => {
            if let Some(callout) = callout {
                find_in_callout_title(source, top_span, callout, query, options, out);
            }
            for child in blocks {
                find_in_block(doc, source, child, top_index, top_span, false, include_inline, query, options, out);
            }
        }
        Block::Table(table) => {
            for cell in &table.head {
                find_in_inline_surface(doc, cell, top_span, include_inline, query, options, out);
            }
            for row in &table.rows {
                for cell in row {
                    find_in_inline_surface(doc, cell, top_span, include_inline, query, options, out);
                }
            }
        }
        Block::Mermaid { source: text, line } => {
            if !text.is_empty() {
                let window = block_surface_window(doc, top_span, *line);
                let hits = find_text(text, query, options);
                push_mapped_surface(source, window, text, hits, top_span, out);
            }
        }
        Block::MathBlock { tex, line } => {
            if !tex.is_empty() {
                let window = block_surface_window(doc, top_span, *line);
                let hits = find_text(tex, query, options);
                push_mapped_surface(source, window, tex, hits, top_span, out);
            }
        }
        Block::HtmlBlock(node) => {
            if top_level {
                if let Some(slice) = source.get(top_span.clone()) {
                    for hit in find_text(slice, query, options) {
                        let start = top_span.start.saturating_add(hit.start);
                        let end = top_span.start.saturating_add(hit.end);
                        if start < end {
                            out.push(start..end);
                        }
                    }
                }
            } else {
                let text = node.text();
                if !text.is_empty() {
                    let hits = find_text(&text, query, options);
                    let start = top_span.start.min(source.len());
                    let end = top_span.end.min(source.len()).max(start);
                    push_mapped_surface(source, start..end, &text, hits, top_span, out);
                }
            }
        }
        Block::FootnoteDefs => {
            for footnote in &doc.footnotes {
                for child in &footnote.blocks {
                    find_in_block(
                        doc,
                        source,
                        child,
                        top_index,
                        &footnote.source,
                        false,
                        include_inline,
                        query,
                        options,
                        out,
                    );
                }
            }
        }
        Block::Toc => find_in_toc(doc, top_index, query, options, out),
        Block::Rule | Block::Image(_) => {}
    }
}

/// Drawn inline text (when this path owns it) plus every inline formula's TeX.
fn find_in_inline_surface(
    doc: &MdDoc,
    inline: &Inline,
    top_span: &Range<usize>,
    include_text: bool,
    query: &str,
    options: &FindOptions,
    out: &mut Vec<Range<usize>>,
) {
    if include_text {
        for hit in find_text(&inline.text, query, options) {
            if let Some(mapped) = inline.source_map.source_range(hit)
                && !mapped.is_empty()
            {
                out.push(mapped);
            }
        }
    }
    for math in &inline.math {
        find_in_inline_math(doc, inline, math, top_span, query, options, out);
    }
}

/// One inline formula's TeX, mapped into its source span.
fn find_in_inline_math(
    doc: &MdDoc,
    inline: &Inline,
    math: &lmdv_md::InlineMath,
    top_span: &Range<usize>,
    query: &str,
    options: &FindOptions,
    out: &mut Vec<Range<usize>>,
) {
    if math.tex.is_empty() {
        return;
    }
    let hits = find_text(&math.tex, query, options);
    if hits.is_empty() {
        return;
    }
    let source = doc.source.as_ref();
    let Some(start) = inline.source_map.source_of(math.range.start) else { return };
    if start > source.len() {
        return;
    }
    let window = start..inline_math_source_end(source, math, start, top_span);
    push_mapped_surface(source, window, &math.tex, hits, top_span, out);
}

/// The source window of an inline formula: from its opening delimiter through
/// its closing delimiter, so a trimmed or space-padded TeX body still maps to
/// the formula's own bytes. Only when the closing delimiter cannot be found in
/// the source does it fall back to the end of the enclosing top-level block.
fn inline_math_source_end(source: &str, math: &lmdv_md::InlineMath, start: usize, top_span: &Range<usize>) -> usize {
    let rest = source.get(start..).unwrap_or("");
    let delimiter = if rest.starts_with("$$") {
        2
    } else if rest.starts_with('$') {
        1
    } else {
        0
    };
    if delimiter > 0
        && let Some(close) = closing_math_delimiter(source, start + delimiter, delimiter)
    {
        return close;
    }
    if delimiter > 0
        && let Some(expected) = start.checked_add(delimiter * 2 + math.tex.len())
        && let Some(slice) = source.get(start..expected)
        && slice.ends_with(if delimiter == 2 { "$$" } else { "$" })
        && slice.len() == delimiter * 2 + math.tex.len()
    {
        return expected;
    }
    let fallback = if top_span.end > start { top_span.end } else { source.len() };
    fallback.min(source.len()).max(start)
}

/// Returns the byte offset just past the closing `delimiter`-byte `$` run that
/// ends the formula opened at `start`, skipping backslash-escaped dollars.
fn closing_math_delimiter(source: &str, start: usize, delimiter: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut index = start;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index += 2;
            continue;
        }
        if bytes[index] == b'$' {
            let mut run = 0usize;
            while index + run < bytes.len() && bytes[index + run] == b'$' {
                run += 1;
            }
            if run >= delimiter {
                return Some(index + delimiter);
            }
            index += run;
            continue;
        }
        index += 1;
    }
    None
}

/// The source window for a block-level Mermaid or math body, skipping an
/// opening code fence's info line when present.
fn block_surface_window(doc: &MdDoc, span: &Range<usize>, line: usize) -> Range<usize> {
    let source = doc.source.as_ref();
    let span_start = span.start.min(source.len());
    let span_end = span.end.min(source.len()).max(span_start);
    let line_start =
        doc.line_starts.get(line).map_or(span_start, |&offset| (offset as usize).min(span_end).max(span_start));
    let line_end = doc
        .line_starts
        .get(line + 1)
        .map_or(span_end, |&offset| (offset as usize).saturating_sub(1).max(line_start).min(span_end));
    if let Some(line_text) = source.get(line_start..line_end) {
        let mut rest = line_text.trim_start();
        while let Some(after) = rest.strip_prefix('>') {
            rest = after.trim_start();
        }
        if rest.starts_with("```") || rest.starts_with("~~~") {
            let content_start = source
                .get(line_start..span_end)
                .and_then(|slice| slice.find('\n'))
                .map_or(span_end, |at| line_start.saturating_add(at).saturating_add(1));
            return content_start.min(span_end)..span_end;
        }
    }
    line_start..span_end
}

/// Maps each hit in `text` to source bytes inside `window`, or to `fallback`
/// when the surface cannot be located precisely.
fn push_mapped_surface(
    source: &str,
    window: Range<usize>,
    text: &str,
    hits: Vec<Range<usize>>,
    fallback: &Range<usize>,
    out: &mut Vec<Range<usize>>,
) {
    if hits.is_empty() {
        return;
    }
    let segments = surface_segments(source, window, text);
    for hit in hits {
        let mapped = map_surface_byte(&segments, hit.start, false)
            .zip(map_surface_byte(&segments, hit.end, true))
            .map(|(start, end)| start..end)
            .filter(|range| !range.is_empty() && range.end <= source.len());
        if let Some(range) = mapped {
            out.push(range);
        } else if !fallback.is_empty() && fallback.start < fallback.end && fallback.end <= source.len() {
            out.push(fallback.clone());
        }
    }
}

/// Byte-to-byte mapping segments for `text` inside `window`: the whole string
/// when it appears exactly, otherwise each line found sequentially in source.
fn surface_segments(source: &str, window: Range<usize>, text: &str) -> Vec<SurfaceSegment> {
    if text.is_empty() || window.start >= window.end {
        return Vec::new();
    }
    let Some(slice) = source.get(window.clone()) else { return Vec::new() };
    if let Some(at) = slice.find(text) {
        return vec![SurfaceSegment { text: 0..text.len(), source: window.start.saturating_add(at) }];
    }
    let mut segments = Vec::new();
    let mut cursor = window.start;
    let mut text_at = 0usize;
    for piece in text.split_inclusive('\n') {
        let content = piece.strip_suffix('\n').unwrap_or(piece);
        let line_start = text_at;
        let line_end = line_start + content.len();
        if !content.is_empty() {
            let mut matched = false;
            if let Some(slice) = source.get(cursor..window.end)
                && let Some(at) = slice.find(content)
            {
                let src = cursor.saturating_add(at);
                segments.push(SurfaceSegment { text: line_start..line_end, source: src });
                cursor = src.saturating_add(content.len());
                matched = true;
            }
            if !matched {
                let trimmed = content.trim();
                if !trimmed.is_empty() {
                    let lead = content.len() - content.trim_start().len();
                    if let Some(slice) = source.get(cursor..window.end)
                        && let Some(at) = slice.find(trimmed)
                    {
                        let src = cursor.saturating_add(at);
                        segments.push(SurfaceSegment {
                            text: line_start + lead..line_start + lead + trimmed.len(),
                            source: src,
                        });
                        cursor = src.saturating_add(trimmed.len());
                    }
                }
            }
        }
        text_at += piece.len();
    }
    segments
}

fn map_surface_byte(segments: &[SurfaceSegment], byte: usize, end: bool) -> Option<usize> {
    if end {
        let target = byte.checked_sub(1)?;
        let segment = segments.iter().find(|segment| segment.text.start <= target && target < segment.text.end)?;
        Some(segment.source.saturating_add(byte.saturating_sub(segment.text.start)))
    } else {
        let segment = segments.iter().find(|segment| segment.text.start <= byte && byte < segment.text.end)?;
        Some(segment.source.saturating_add(byte.saturating_sub(segment.text.start)))
    }
}

/// A custom callout title, mapped to its bytes on the alert marker line.
fn find_in_callout_title(
    source: &str,
    span: &Range<usize>,
    callout: &Callout,
    query: &str,
    options: &FindOptions,
    out: &mut Vec<Range<usize>>,
) {
    let Some(title) = callout.title.as_deref().filter(|title| !title.is_empty()) else { return };
    let hits = find_text(title, query, options);
    if hits.is_empty() {
        return;
    }
    let Some(slice) = source.get(span.clone()) else { return };
    let marker = format!("[!{}]", callout.kind.marker());
    if let Some(start) = callout_title_source(source, span, &marker, title) {
        for hit in hits {
            let start = start.saturating_add(hit.start);
            let end = start.saturating_add(hit.len());
            if start < end && end <= source.len() {
                out.push(start..end);
            }
        }
        return;
    }
    if let Some(at) = slice.find(title) {
        let start = span.start.saturating_add(at);
        for hit in hits {
            let hit_start = start.saturating_add(hit.start);
            let hit_end = start.saturating_add(hit.end);
            if hit_start < hit_end && hit_end <= source.len() {
                out.push(hit_start..hit_end);
            }
        }
    } else if !span.is_empty() && span.start < span.end && span.end <= source.len() {
        for _ in hits {
            out.push(span.clone());
        }
    }
}

/// Scans the alert's marker line inside `span` for `title` after
/// `[!KIND]`, returning its source byte offset.
fn callout_title_source(source: &str, span: &Range<usize>, marker: &str, title: &str) -> Option<usize> {
    let slice = source.get(span.clone())?;
    let mut offset = 0usize;
    for line in slice.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        if let Some(at) = find_ascii_case_insensitive(content, marker) {
            let after = content.get(at + marker.len()..).unwrap_or("");
            if (after.is_empty() || after.starts_with([' ', '\t']))
                && let Some(pos) = after.find(title)
            {
                return Some(
                    span.start
                        .saturating_add(offset)
                        .saturating_add(at)
                        .saturating_add(marker.len())
                        .saturating_add(pos),
                );
            }
        }
        offset = offset.saturating_add(line.len());
    }
    None
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let haystack = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|window| window.eq_ignore_ascii_case(needle))
}

/// Generated TOC labels: each heading after `[TOC]` that is included in the
/// table maps its label bytes back through the heading's inline source map.
/// Hits already found on the heading itself collapse in the final dedup.
fn find_in_toc(doc: &MdDoc, toc_index: usize, query: &str, options: &FindOptions, out: &mut Vec<Range<usize>>) {
    for heading in &doc.headings {
        if !heading.in_toc || heading.block <= toc_index || heading.text.is_empty() {
            continue;
        }
        let hits = find_text(&heading.text, query, options);
        if hits.is_empty() {
            continue;
        }
        let Some(Block::Heading { inline, .. }) = doc.blocks.get(heading.block) else { continue };
        let (projected, segments) = label_projection(inline);
        let Some(label_at) = projected.find(heading.text.as_str()) else {
            if let Some(span) = doc.block_spans.get(heading.block)
                && !span.source.is_empty()
            {
                for _ in &hits {
                    out.push(span.source.clone());
                }
            }
            continue;
        };
        for hit in hits {
            let rendered = map_surface_byte(&segments, label_at.saturating_add(hit.start), false)
                .zip(map_surface_byte(&segments, label_at.saturating_add(hit.end), true))
                .map(|(start, end)| start..end);
            let mapped =
                rendered.and_then(|range| inline.source_map.source_range(range)).filter(|range| !range.is_empty());
            if let Some(range) = mapped {
                out.push(range);
            } else if let Some(span) = doc.block_spans.get(heading.block)
                && !span.source.is_empty()
            {
                out.push(span.source.clone());
            }
        }
    }
}

/// The TOC label text for one heading (inline text without object markers)
/// and the segments mapping each projected byte to the inline rendered byte.
fn label_projection(inline: &Inline) -> (String, Vec<SurfaceSegment>) {
    let mut label = String::new();
    let mut segments = Vec::new();
    let mut segment_text_start = 0usize;
    let mut segment_inline_start = 0usize;
    let mut segment_len = 0usize;
    for (index, ch) in inline.text.char_indices() {
        if ch == lmdv_md::OBJECT_CHAR {
            if segment_len > 0 {
                segments.push(SurfaceSegment {
                    text: segment_text_start..segment_text_start + segment_len,
                    source: segment_inline_start,
                });
                segment_len = 0;
            }
            continue;
        }
        if segment_len == 0 {
            segment_text_start = label.len();
            segment_inline_start = index;
        }
        label.push(ch);
        segment_len += ch.len_utf8();
    }
    if segment_len > 0 {
        segments.push(SurfaceSegment {
            text: segment_text_start..segment_text_start + segment_len,
            source: segment_inline_start,
        });
    }
    (label, segments)
}

/// The source and drawn byte ranges of each line of a code block's text,
/// mirroring `lmdv-md`'s private helper for the same drawn surface.
fn code_segments(source: &str, code: &str, span: &Range<usize>) -> Vec<(Range<usize>, Range<usize>)> {
    let Some(block) = source.get(span.clone()) else { return Vec::new() };
    let indent = block.len() - block.trim_start_matches(' ').len();
    let fenced = indent <= 3 && {
        let rest = &block[indent..];
        rest.starts_with("```") || rest.starts_with("~~~")
    };
    let mut cursor = if fenced { block.find('\n').map_or(block.len(), |at| at + 1) } else { 0 };
    let mut drawn = 0usize;
    let mut segments = Vec::new();
    for line in code.split('\n') {
        if !line.is_empty()
            && let Some(at) = block[cursor..].find(line)
        {
            let start = span.start + cursor + at;
            segments.push((drawn..drawn + line.len(), start..start + line.len()));
            cursor += at + line.len();
        }
        drawn += line.len() + 1;
    }
    segments
}

/// `n` steps forward, `N` (or Shift+n) backward, with no command modifier.
fn bare_n(event: &KeyEvent) -> Option<bool> {
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.logo {
        return None;
    }
    match &event.key {
        Key::Text(text) if text.eq_ignore_ascii_case("n") => Some(text != "N" && !event.mods.shift),
        _ => None,
    }
}
