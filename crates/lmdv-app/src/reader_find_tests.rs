//! Reading find: matching, prefill, the per-tab bar, `--line` paint and the
//! renderer reveal key (R-10, R-16–R-19, F-16).

use lmdv_edit::FindOptions;
use lmdv_md::match_ranges;
use lmdv_render::{HighlightKind, highlight_key};
use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime, Tx};
use tempfile::TempDir;

use crate::reader_find::{
    FindBand, FindReveal, READER_FIND_BAND, ReaderFind, find_in_document, find_in_document_with, find_reveal,
    reader_find_prefill, refresh_tab, selection_in_article,
};
use crate::section::{SECTION_LINE_HEIGHT, SectionLineFrame, SectionSegment};
use crate::test_support;
use crate::view::{READER_MARKDOWN, scene_reader_find, view};
use crate::window::{Mode, Tab, WindowState};

fn window(temp: &TempDir) -> WindowState {
    WindowState::new(test_support::shared(temp))
}

fn command(letter: char) -> KeyEvent {
    KeyEvent { key: Key::Command(letter), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } }
}

fn plain(key: Key) -> KeyEvent {
    KeyEvent { key, mods: Mods::default() }
}

fn render(state: WindowState) -> Vec<ElementInfo> {
    let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
    runtime.frame(0.0);
    runtime.elements()
}

fn runtime(state: WindowState) -> Runtime<WindowState> {
    let mut runtime = Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
    runtime.poll = Some(|state: &mut WindowState, now, tx| state.poll(now, tx));
    runtime
}

fn settle(runtime: &mut Runtime<WindowState>, frames: usize) {
    for _ in 0..frames {
        runtime.frame(1.0 / 60.0);
    }
}

fn has_key(elements: &[ElementInfo], key: &str) -> bool {
    elements.iter().any(|element| element.key.as_deref() == Some(key))
}

fn text_at(elements: &[ElementInfo], key: &str) -> Option<String> {
    elements.iter().find(|element| element.key.as_deref() == Some(key)).and_then(|element| element.text.clone())
}

fn active_tab(state: &WindowState) -> &Tab {
    state.active_tab().expect("an active tab")
}

#[test]
fn modifier_click_adds_a_second_caret_in_the_reader_find_field() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Find", "alpha beta gamma\n");
    state.show_reader_find("alpha beta gamma");
    let mut runtime = runtime(state);
    runtime.frame(0.0);
    runtime.frame(1.0 / 60.0);
    let rect = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(crate::reader_find::READER_FIND_QUERY_KEY))
        .expect("the reading find query field");
    let left = rect.rect[0] + rect.inset[0];
    let width = (rect.rect[2] - rect.inset[0] - rect.inset[2]).max(1.0);
    let y = rect.rect[1] + rect.inset[1] + 8.0;
    for (fraction, mods) in [(0.2, Mods::default()), (0.7, Mods { ctrl: true, cmd: true, ..Mods::default() })] {
        let x = left + width * fraction;
        runtime.physical_input(rune::PhysicalInput::Modifiers(mods));
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.physical_input(rune::PhysicalInput::Modifiers(Mods::default()));
        runtime.frame(1.0 / 60.0);
    }
    let carets = active_tab(&runtime.state).view.reader_find.query.carets();
    assert_eq!(carets.len(), 2, "Ctrl+click also adds a caret in non-editor fields: {carets:?}");
}

#[test]
fn matching_is_case_insensitive_plain_and_in_document_order() {
    let doc = lmdv_md::parse(
        "# Akeneo\n\nAkeneo and akeneo.\n\n| Field | Value |\n| --- | --- |\n| Akeneo | x |\n\n**Akeneo** works.\n",
    );
    let hits = find_in_document(&doc, "akeneo");
    assert_eq!(hits.len(), 5, "heading, paragraph twice, cell and strong text: {hits:?}");
    for hit in &hits {
        assert_eq!(doc.source[hit.clone()].to_lowercase(), "akeneo", "every hit is the drawn word, not a marker");
    }
    assert!(hits.windows(2).all(|pair| pair[0].start < pair[1].start), "document order");

    assert!(find_in_document(&doc, "Akeneo|akeneo").is_empty(), "no regex");
    assert!(find_in_document(&doc, "a.*o").is_empty(), "no regex");
    let accented = lmdv_md::parse("Beyoncé\n");
    assert!(find_in_document(&accented, "beyonce").is_empty(), "no accent folding");
    assert_eq!(find_in_document(&accented, "BEYONCÉ").len(), 1, "case-insensitive non-ASCII");
    assert!(find_in_document(&doc, "").is_empty(), "an empty query matches nothing");
}

#[test]
fn the_reader_and_the_parser_agree_on_the_same_hits() {
    // OI-024: the app asks `MdDoc::find`; there is only one matching rule.
    let source = "# Alpha\n\nAlpha **alpha**.\n\n```\nalpha\n```\n";
    let doc = lmdv_md::parse(source);
    let expected = doc.find("alpha");
    assert_eq!(find_in_document(&doc, "alpha"), expected);

    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Find", source);
    state.show_reader_find("alpha");
    assert_eq!(active_tab(&state).view.reader_find.matches, expected);
}

#[test]
fn marks_and_link_targets_are_not_searchable_but_code_is() {
    let doc = lmdv_md::parse("[**Akeneo**](https://example.com/secret)\n\n```rust\nlet akeneo = 1;\n```\n");
    let hits = find_in_document(&doc, "akeneo");
    assert_eq!(hits.len(), 2, "the link text and the code body: {hits:?}");
    assert_eq!(&doc.source[hits[0].clone()], "Akeneo");
    assert_eq!(&doc.source[hits[1].clone()], "akeneo");
    assert!(find_in_document(&doc, "secret").is_empty(), "a link destination is not drawn text");
}

#[test]
fn non_ascii_lowercasing_keeps_byte_offsets() {
    // `İ` lowercases to two characters in the folded string; the returned range
    // still covers the original character exactly.
    assert_eq!(match_ranges("İstanbul", "i̇stanbul"), vec![0..9]);
    assert_eq!(match_ranges("AKENEO akeneo", "akeneo"), vec![0..6, 7..13]);
    assert!(match_ranges("abc", "").is_empty());
}

#[test]
fn prefill_takes_the_first_line_trimmed_and_capped() {
    assert_eq!(reader_find_prefill("  Akeneo  \nsecond line"), "Akeneo");
    assert_eq!(reader_find_prefill("\n\n  two words \n"), "two words");
    assert_eq!(reader_find_prefill("   "), "");
    assert_eq!(reader_find_prefill("  ken  "), "ken", "a partial word is not expanded");
    let long = "x".repeat(140);
    assert_eq!(reader_find_prefill(&long).chars().count(), 100);
}

#[test]
fn the_counter_reads_current_of_total_and_zero_of_zero() {
    let mut find = ReaderFind::default();
    assert_eq!(find.counter(), "0/0");

    find.matches = vec![1..2, 5..6];
    assert_eq!(find.counter(), "1/2");
    assert!(find.step(1));
    assert_eq!(find.counter(), "2/2");
    assert!(find.step(1), "next wraps");
    assert_eq!(find.current, 0);
    assert!(find.step(-1), "previous wraps");
    assert_eq!(find.current, 1);

    find.close();
    assert_eq!(find.counter(), "0/0");
    assert!(!find.step(1), "nothing to step after close");
}

#[test]
fn the_bar_opens_with_hits_and_keeps_its_query_per_tab() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let first = state.open_synthetic("One", "# Alpha\n\nAlpha beta.\n");
    state.show_reader_find("alpha");
    assert!(active_tab(&state).view.reader_find.open);
    assert_eq!(active_tab(&state).view.reader_find.query.text, "alpha");
    assert_eq!(active_tab(&state).view.reader_find.matches.len(), 2);
    assert_eq!(active_tab(&state).view.reader_find.counter(), "1/2");

    let second = state.open_synthetic("Two", "Beta only.\n");
    state.show_reader_find("beta");
    assert_eq!(active_tab(&state).view.reader_find.query.text, "beta");
    assert_eq!(active_tab(&state).view.reader_find.matches.len(), 1);

    assert!(state.activate_tab(first));
    assert!(active_tab(&state).view.reader_find.open);
    assert_eq!(active_tab(&state).view.reader_find.query.text, "alpha", "the first tab's bar comes back");
    assert_eq!(active_tab(&state).view.reader_find.matches.len(), 2);
    assert_eq!(active_tab(&state).view.reader_find.counter(), "1/2");

    assert!(state.activate_tab(second));
    assert_eq!(active_tab(&state).view.reader_find.query.text, "beta");
}

#[test]
fn zero_hits_show_zero_of_zero_and_paint_nothing() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("None", "Alpha\n");
    state.show_reader_find("zzz");
    assert_eq!(active_tab(&state).view.reader_find.counter(), "0/0");
    assert!(active_tab(&state).view.reader_find.matches.is_empty());
    assert!(state.reader_highlights(active_tab(&state)).is_empty());
}

#[test]
fn entering_edit_mode_closes_the_reading_bar_and_ctrl_f_is_the_editor_panel() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Find", "# Alpha\n\nAlpha.\n");
    state.show_reader_find("alpha");
    assert!(active_tab(&state).view.reader_find.open);

    let mut tx = Tx::default();
    assert!(state.enter_editor(None, &mut tx));
    assert_eq!(active_tab(&state).view.mode, Mode::Editor);
    assert!(!active_tab(&state).view.reader_find.open, "the reading bar closes on entry");
    assert!(active_tab(&state).view.reader_find.matches.is_empty());

    assert!(state.run_command("edit.find", &mut tx));
    assert!(active_tab(&state).view.find_bar.open, "Ctrl+F opens the editor's panel");

    state.leave_editor(&mut tx);
    assert_eq!(active_tab(&state).view.mode, Mode::Viewer);
    assert!(!active_tab(&state).view.reader_find.open, "returning to reading does not reopen it");
}

#[test]
fn n_and_shift_n_step_only_while_the_bar_is_open() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Steps", "alpha alpha alpha\n");
    let mut tx = Tx::default();

    assert!(!state.viewer_context_key(&plain(Key::Text("n".into())), &mut tx), "R-10: closed means nothing");

    state.show_reader_find("alpha");
    assert_eq!(active_tab(&state).view.reader_find.current, 0);
    assert!(state.viewer_context_key(&plain(Key::Text("n".into())), &mut tx));
    assert_eq!(active_tab(&state).view.reader_find.current, 1);
    assert!(state.viewer_context_key(&plain(Key::Text("N".into())), &mut tx));
    assert_eq!(active_tab(&state).view.reader_find.current, 0);
    assert!(state.viewer_context_key(&plain(Key::Text("N".into())), &mut tx));
    assert_eq!(active_tab(&state).view.reader_find.current, 2, "N wraps backwards");

    // A modified key is never `n`.
    assert!(!state.viewer_context_key(&command('n'), &mut tx));
}

#[test]
fn the_line_flash_paints_as_a_line_highlight_until_it_expires() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Line", "# One\n\nfirst\n\n## Two\n\nsecond\n");
    state.set_pending_line(7);
    let mut tx = Tx::default();
    assert!(state.apply_line_target(2.0, &mut tx));
    let flash = state.reading.line_flash.clone().expect("the line is painted");
    assert_eq!(&"# One\n\nfirst\n\n## Two\n\nsecond\n"[flash.range.clone()], "second");

    let highlights = state.reader_highlights(active_tab(&state));
    assert_eq!(highlights.len(), 1);
    assert_eq!(highlights[0].kind, HighlightKind::Line);
    assert_eq!(highlights[0].range, flash.range);

    assert!(state.expire_line_flash(flash.until + 0.1));
    assert!(state.reader_highlights(active_tab(&state)).is_empty(), "the flash clears its paint");
}

#[test]
fn every_hit_is_find_the_current_is_also_current_and_the_line_is_last() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Paint", "# Alpha\n\nAlpha and alpha.\n");
    state.show_reader_find("alpha");
    state.set_pending_line(1);
    let mut tx = Tx::default();
    assert!(state.apply_line_target(0.0, &mut tx));

    let tab = active_tab(&state);
    let find = &tab.view.reader_find;
    let highlights = state.reader_highlights(tab);
    let total = find.matches.len();
    assert_eq!(highlights.len(), total + 2, "every hit, the current again and the line");
    for (index, range) in find.matches.iter().enumerate() {
        assert_eq!(highlights[index].kind, HighlightKind::Find);
        assert_eq!(&highlights[index].range, range);
    }
    assert_eq!(highlights[total].kind, HighlightKind::Current);
    assert_eq!(highlights[total].range, find.matches[find.current]);
    assert_eq!(highlights[total + 1].kind, HighlightKind::Line);
}

#[test]
fn closing_drops_the_hits_and_their_paint() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Close", "alpha\n");
    state.show_reader_find("alpha");
    let mut tx = Tx::default();
    state.close_reader_find(&mut tx);
    assert!(!active_tab(&state).view.reader_find.open);
    assert!(active_tab(&state).view.reader_find.matches.is_empty());
    assert!(state.reader_highlights(active_tab(&state)).is_empty());
    assert_eq!(active_tab(&state).view.reader_find.query.text, "alpha", "the query stays for the next open");
}

#[test]
fn a_parse_that_lands_refreshes_an_open_bar() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Refresh", "alpha\n");
    state.show_reader_find("alpha");
    assert_eq!(active_tab(&state).view.reader_find.matches.len(), 1);

    // Simulate a reparsed model with the same query and a second hit.
    let tab = state.active_tab_mut().expect("tab");
    let revision = tab.view.reader.as_ref().map(|doc| doc.revision).unwrap_or(0);
    tab.view.reader = Some(std::sync::Arc::new(lmdv_md::parse_with_revision("alpha alpha\n", revision + 1)));
    tab.view.reader_revision = Some(revision + 1);
    refresh_tab(tab);
    assert_eq!(tab.view.reader_find.matches.len(), 2);
    assert_eq!(tab.view.reader_find.revision, Some(revision + 1));
}

#[test]
fn a_folder_search_query_prefills_the_opened_tabs_bar() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let first = state.open_synthetic("One", "alpha\n");
    let second = state.open_synthetic("Two", "beta beta\n");
    state.activate_tab(first);

    let mut tx = Tx::default();
    assert!(state.prefill_reader_find(second, "beta", false, &mut tx));
    let tab = state.tab(second).expect("the background tab");
    assert!(tab.view.reader_find.open);
    assert_eq!(tab.view.reader_find.query.text, "beta");
    assert_eq!(tab.view.reader_find.matches.len(), 2);
    assert_eq!(state.active_tab().map(|tab| tab.id), Some(first), "a background carry keeps the front tab");

    assert!(state.prefill_reader_find(first, "alpha", true, &mut tx));
    assert!(active_tab(&state).view.reader_find.open);
    assert_eq!(active_tab(&state).view.reader_find.query.text, "alpha");
}

#[test]
fn the_runtime_opens_the_bar_with_ctrl_f_and_focuses_the_query() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Find", "# Alpha\n\nAlpha beta.\n");
    let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
    runtime.frame(0.0);

    runtime.update(|state, tx| state.open_reader_find(tx));
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(active_tab(&runtime.state).view.reader_find.open);
    let elements = runtime.elements();
    assert!(has_key(&elements, "reader-find-bar"), "the floating bar is drawn");
    assert!(has_key(&elements, "reader-find-query"));
    assert!(has_key(&elements, "reader-find-count"));
    assert!(has_key(&elements, "reader-find-prev"));
    assert!(has_key(&elements, "reader-find-next"));
    assert!(has_key(&elements, "reader-find-close"));
    let query =
        elements.iter().find(|element| element.key.as_deref() == Some("reader-find-query")).expect("the query field");
    assert_eq!(query.role, "textbox");
    assert!(query.focused, "R-16 focuses the input");
    assert_eq!(text_at(&elements, "reader-find-count").as_deref(), Some("0/0"));
}

#[test]
fn the_scene_shows_the_bar_and_its_count() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    scene_reader_find(&mut state);
    let elements = render(state);
    assert!(has_key(&elements, "reader-find-bar"));
    assert!(has_key(&elements, "reader-find-query"));
    let count = text_at(&elements, "reader-find-count").expect("the counter");
    assert!(count != "0/0", "the scene's query has hits: {count}");
}

#[test]
fn the_current_hit_key_is_revealed_in_the_article() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Long", READER_MARKDOWN);
    let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
    runtime.frame(0.0);

    // The query's only hit is the last heading of the document, far below the
    // first viewport. The first frame paints the highlight under `hl-1` (the
    // Current entry after the Find entry), and the next change reveals it.
    runtime.update(|state, _| state.show_reader_find("Seven point one"));
    runtime.frame(0.0);
    runtime.update(|state, tx| state.reader_find_changed(tx));
    runtime.frame(0.0);
    runtime.frame(0.0);

    let tab = active_tab(&runtime.state);
    assert_eq!(tab.view.reader_find.matches.len(), 1);
    let article = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(crate::reader::ARTICLE_KEY))
        .expect("the article column");
    assert!(
        article.scrolled[1] > 0.0,
        "the current hit's highlight key was revealed (scrolled {})",
        article.scrolled[1]
    );

    let highlights = runtime.state.reader_highlights(tab);
    let expected_key = highlight_key(highlights.len() - 1);
    assert_eq!(runtime.state.reader_find_scroll_key(tab), Some(expected_key), "the current entry's paint key");
    assert_eq!(highlights.len(), 2, "one Find entry and the Current duplicate");
    assert_eq!(highlights[0].kind, HighlightKind::Find);
    assert_eq!(highlights[1].kind, HighlightKind::Current);
    assert_eq!(highlights[0].range, highlights[1].range);
}

#[test]
fn the_prefill_only_takes_a_selection_inside_the_article() {
    assert!(selection_in_article(
        "kit-root/shell/split/main-column/main-row/main-pane/window-body/content-pane/reader-pane/article-scroll/article-row/article/doc/b0/h0"
    ));
    assert!(!selection_in_article("kit-root/shell/reader-find-bar/reader-find-query/input"), "the find bar");
    assert!(!selection_in_article("kit-root/shell/split/right/outline-filter/input"), "the outline filter");
    assert!(!selection_in_article("kit-root/shell/browser-search/input"), "the folder search");
}

#[test]
fn ctrl_f_prefills_from_a_non_collapsed_article_selection() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Quiet", READER_MARKDOWN);
    let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.select_text("h0", 0..14));
    runtime.frame(0.0);
    runtime.update(|state, tx| state.open_reader_find(tx));
    runtime.frame(0.0);
    let find = &active_tab(&runtime.state).view.reader_find;
    assert_eq!(find.query.text, "The quiet page", "the selection becomes the query (R-17)");
    assert_eq!(find.query.range(), (0, 14), "the input is selected, so typing replaces it");
}

#[test]
fn ctrl_f_prefills_a_partial_word_exactly_without_expanding_it() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Partial", "# Akeneo\n\nAkeneo body.\n");
    let mut runtime = runtime(state);
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.select_text("h0", 1..4));
    runtime.frame(0.0);
    runtime.update(|state, tx| state.open_reader_find(tx));
    runtime.frame(0.0);
    let find = &active_tab(&runtime.state).view.reader_find;
    assert_eq!(find.query.text, "ken", "no word expansion: the selected bytes are the query");
    assert_eq!(find.query.range(), (0, 3), "the whole prefill is selected");
    assert_eq!(find.matches.len(), 2, "both drawn occurrences of the partial word are found");
    let query = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("reader-find-query"))
        .expect("the query field");
    assert!(query.focused, "R-16/R-17: the field keeps the keyboard");
}

#[test]
fn a_selection_across_a_code_span_prefills_its_drawn_text() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Code", "Before **bold** and `code` after.\n");
    let mut runtime = runtime(state);
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.select_text("b0-text-0", 0..27));
    runtime.frame(0.0);
    runtime.update(|state, tx| state.open_reader_find(tx));
    runtime.frame(0.0);
    let find = &active_tab(&runtime.state).view.reader_find;
    assert_eq!(find.query.text, "Before bold and code after.", "the drawn text, never the markers");
    assert!(!find.query.text.contains('\n'), "one line");
    assert_eq!(find.matches.len(), 1, "the prefill finds the paragraph it came from");
}

#[test]
fn a_selection_across_an_inline_image_drops_the_object_marker() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("notes");
    std::fs::create_dir_all(&root).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/img/test.png");
    std::fs::copy(fixture, root.join("dot.png")).unwrap();
    std::fs::write(root.join("note.md"), "Before ![dot](./dot.png) after.\n").unwrap();
    let mut state = window(&temp);
    state.shared().set_headless();
    state.open_path(root.join("note.md"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while state.active_tab().and_then(|tab| tab.view.reader.as_ref()).is_none() && std::time::Instant::now() < deadline
    {
        state.poll(0.0, &mut Tx::default());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(state.active_tab().and_then(|tab| tab.view.reader.as_ref()).is_some(), "the page parsed");
    let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.select_text("b0-text-0", 0..100));
    runtime.frame(0.0);
    runtime.update(|state, tx| state.open_reader_find(tx));
    runtime.frame(0.0);
    let query = active_tab(&runtime.state).view.reader_find.query.text.clone();
    assert_eq!(query, "Before  after.", "the exact selected text: the object is uncopied, not replaced");
    assert!(!query.contains('\u{fffc}'), "the object placeholder is not a find query: {query:?}");
    assert!(!query.contains('\n'), "one line: {query:?}");
    assert_eq!(query.split_whitespace().collect::<Vec<_>>(), ["Before", "after."], "the text on both sides");
}

#[test]
fn a_selection_that_trims_to_nothing_opens_an_empty_query() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Gap", "alpha  beta\n");
    state.show_reader_find("alpha");
    assert_eq!(active_tab(&state).view.reader_find.matches.len(), 1);
    let mut runtime = runtime(state);
    runtime.frame(0.0);
    // The two spaces between the words: a real, non-collapsed selection that
    // trims to nothing.
    runtime.update(|_, tx| tx.select_text("b0-text-0", 5..7));
    runtime.frame(0.0);
    runtime.update(|state, tx| state.open_reader_find(tx));
    runtime.frame(0.0);
    let find = &active_tab(&runtime.state).view.reader_find;
    assert!(find.open);
    assert_eq!(find.query.text, "", "the whitespace selection is the query, not the last query");
    assert!(find.matches.is_empty(), "an empty query has no hits");
    assert_eq!(find.counter(), "0/0");
    assert_eq!(find.query.range(), (0, 0));
    let query = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("reader-find-query"))
        .expect("the query field");
    assert!(query.focused, "the field keeps the keyboard");
}

// ---- R-19: painted-box reveal --------------------------------------------

fn capture_hit_batch(source: &str, query: &str) -> (Runtime<WindowState>, u32, String, rune::HighlightLayoutBatch) {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Painted", source);
    let tab_id = active_tab(&state).id;
    state.show_reader_find(query);
    let key = active_tab(&state).view.reader_find.matches.len();
    let key = highlight_key(key);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let reader = slot.clone();
    let query_key = key.clone();
    let mut runtime = runtime(state);
    runtime.frame(0.0);
    runtime.update(move |_: &mut WindowState, tx| {
        tx.read_highlights_after_layout(
            crate::reader::ARTICLE_SCROLL_KEY,
            [query_key],
            move |_: &mut WindowState, batch, tx| {
                *reader.borrow_mut() = Some(batch);
                tx.live_only();
            },
        );
    });
    runtime.frame(0.0);
    let batch = slot.borrow_mut().take().expect("the post-layout batch");
    (runtime, tab_id, key, batch)
}

#[test]
fn a_wrapped_match_centres_from_the_union_of_its_painted_lines() {
    let query = "ALPHA BETA GAMMA DELTA EPSILON ZETA ETA THETA IOTA KAPPA LAMBDA MU NU XI OMICRON PI RHO SIGMA TAU";
    let filler = "filler line for scrolling\n\n";
    let source = format!(
        "{}## Target\n\nleading words before the match {query} trailing words after it.\n{}",
        filler.repeat(80),
        filler.repeat(40)
    );
    let (mut runtime, _, _, batch) = capture_hit_batch(&source, query);
    let hit = batch.highlights[0].as_ref().expect("the wrapped hit is painted");
    let first = hit.lines[0];
    let first_centre = first[1] + first[3] / 2.0;
    let union_centre = (hit.top() + hit.bottom()) / 2.0;
    assert!(hit.lines.len() >= 2, "the query wraps: {:#?}", hit.lines);
    assert!(
        (union_centre - first_centre).abs() > 1.0,
        "the union is not the first line: {union_centre} vs {first_centre}"
    );

    runtime.update(|state, tx| state.reader_find_changed(tx));
    settle(&mut runtime, 150);
    let elements = runtime.elements();
    let viewport = elements
        .iter()
        .find(|element| element.key.as_deref() == Some(crate::reader::ARTICLE_SCROLL_KEY))
        .expect("the article viewport")
        .rect;
    let mark = elements.iter().find(|element| element.key.as_deref() == Some("hl-1")).expect("the current paint");
    let centre = mark.rect[1] + mark.rect[3] / 2.0;
    assert!(
        (centre - (viewport[1] + viewport[3] / 2.0)).abs() < 1.0,
        "the union of lines is centred: {centre}, first-line centre would be {first_centre}"
    );
}

#[test]
fn a_wide_tables_far_right_hit_centres_its_inner_scroller_only_on_the_find_path() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Wide", crate::table_ui::TABLE_SCENE_MARKDOWN);
    state.show_reader_find("REF-2026-0001");
    let mut runtime = runtime(state);
    runtime.frame(0.0);
    runtime.update(|state, tx| state.reader_find_changed(tx));
    settle(&mut runtime, 20);

    let elements = runtime.elements();
    let scroll = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("scroll") && element.path.contains("/table-block-"))
        .expect("the wide table's inner scroller");
    let mark = elements.iter().find(|element| element.key.as_deref() == Some("hl-1")).expect("the current paint");
    assert!(
        ((mark.rect[0] + mark.rect[2] / 2.0) - (scroll.rect[0] + scroll.rect[2] / 2.0)).abs() < 1.0,
        "R-19 centres the painted box in bN/scroll, not just past its 40 pt margin"
    );

    // A non-find reveal of the same far-right text keeps the renderer's 40 pt
    // reveal margin: the find path does not change any other reveal path.
    assert_eq!(lmdv_render::HORIZONTAL_REVEAL_MARGIN, 40.0);
    let far = elements
        .iter()
        .find(|element| {
            element.path.contains("/c5/") && element.key.as_deref().is_some_and(|key| key.starts_with("b2-text-"))
        })
        .expect("the far-right cell's text")
        .key
        .clone()
        .expect("a key");
    let mut plain = rune::Runtime::new(
        WindowState::new(test_support::shared(&temp)),
        view,
        (1100.0, 760.0),
        rune::Env::new(false, 2.0),
    );
    plain.poll = Some(|state: &mut WindowState, now, tx| state.poll(now, tx));
    plain.state.open_synthetic("Plain", crate::table_ui::TABLE_SCENE_MARKDOWN);
    plain.frame(0.0);
    let scroll_key = plain
        .elements()
        .iter()
        .find(|element| element.key.as_deref() == Some("scroll") && element.path.contains("/table-block-"))
        .expect("the plain table's scroller")
        .path
        .clone();
    plain.update(move |_, tx: &mut Tx| tx.scroll_into_view(far));
    settle(&mut plain, 20);
    let elements = plain.elements();
    let scroller = elements.iter().find(|element| element.path == scroll_key).expect("the scroller");
    let text = elements
        .iter()
        .find(|element| {
            element.path.contains("/c5/") && element.key.as_deref().is_some_and(|key| key.starts_with("b2-text-"))
        })
        .expect("the revealed text");
    let right_gap = scroller.rect[0] + scroller.rect[2] - (text.rect[0] + text.rect[2]);
    assert!((right_gap - 40.0).abs() < 1.5, "a non-find reveal leaves HORIZONTAL_REVEAL_MARGIN: right gap {right_gap}");
}

#[test]
fn a_first_frame_without_a_painted_hit_keeps_the_block_proxy_fallback() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Long", READER_MARKDOWN);
    state.show_reader_find("Seven point one");
    let tab_id = active_tab(&state).id;
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let reader = slot.clone();
    let mut runtime = runtime(state);
    runtime.frame(0.0);
    // A key nothing paints yields the same `None` batch a first frame gets.
    runtime.update(move |_: &mut WindowState, tx| {
        tx.read_highlights_after_layout(
            crate::reader::ARTICLE_SCROLL_KEY,
            ["hl-999"],
            move |_: &mut WindowState, batch, tx| {
                *reader.borrow_mut() = Some(batch);
                tx.live_only();
            },
        );
    });
    runtime.frame(0.0);
    let batch = slot.borrow_mut().take().expect("the post-layout batch");
    assert!(batch.highlights[0].is_none(), "no hit mounted yet");
    assert!(active_tab(&runtime.state).view.reader_find.band.get().is_some(), "the block proxy was published");

    let seq = active_tab(&runtime.state).view.reader_find.reveal_seq;
    runtime.update(move |state, tx| state.apply_find_hit(tab_id, seq, "hl-1".to_owned(), batch, true, tx));
    let probe = active_tab(&runtime.state).view.reader_find.probe.clone().expect("the fallback armed one probe");
    assert_eq!(probe.wait, 1, "upstream's extra frame before the answer");
    runtime.frame(1.0 / 60.0);
    settle(&mut runtime, 150);
    assert!(active_tab(&runtime.state).view.reader_find.probe.is_none(), "the probe was answered");
    let elements = runtime.elements();
    let viewport = elements
        .iter()
        .find(|element| element.key.as_deref() == Some(crate::reader::ARTICLE_SCROLL_KEY))
        .expect("the article viewport")
        .rect;
    let mark = elements.iter().find(|element| element.key.as_deref() == Some("hl-1")).expect("the current paint");
    assert!(
        ((mark.rect[1] + mark.rect[3] / 2.0) - (viewport[1] + viewport[3] / 2.0)).abs() < 1.0,
        "the probe's painted box centres the hit"
    );
}

// ---- R-17: the block menu's Find in document -----------------------------

#[test]
fn the_block_menus_find_in_document_uses_the_selection_prefill_and_focuses_the_query() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Quiet", READER_MARKDOWN);
    let mut runtime = runtime(state);
    runtime.frame(0.0);
    runtime.update(|_, tx| tx.select_text("h0", 0..14));
    runtime.frame(0.0);
    runtime.update(|state, tx| {
        // The right-click that opened the menu, then its Find in document row.
        state.show_block_menu(
            &lmdv_render::BlockRef {
                key: "b0".to_owned(),
                line: 0,
                end_line: 1,
                code: false,
                text: "The quiet page".to_owned(),
                texts: Vec::new(),
            },
            rune::PointerPress { x: 40.0, y: 60.0 },
        );
        assert!(state.block_menu().is_some());
        state.find_in_document_from_block_menu(tx);
    });
    runtime.frame(0.0);

    let find = &active_tab(&runtime.state).view.reader_find;
    assert!(find.open, "R-17: Find in document opens the reading bar");
    assert_eq!(find.query.text, "The quiet page", "the same query Ctrl+F would prefill");
    assert_eq!(find.query.range(), (0, 14), "the query is selected for typing");
    assert_eq!(find.matches.len(), 1, "the hit is already revealed");
    assert!(runtime.state.block_menu().is_none(), "the menu closes behind the bar");
    let query = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("reader-find-query"))
        .expect("the query field");
    assert!(query.focused, "the field takes the keyboard");
}

// ---- R-19: the scroll band ----------------------------------------------

#[test]
fn a_block_clear_of_both_bands_reveals_without_centring() {
    let viewport = 700.0;
    let safe = FindBand { top: 200.0, bottom: 480.0 };
    assert_eq!(find_reveal(Some(safe), viewport, READER_FIND_BAND, 60.0), FindReveal::IntoView);
    // R-19's edges: inside 60 points of the top band or the bottom edge centres.
    let top = FindBand { top: 40.0, bottom: 300.0 };
    assert_eq!(find_reveal(Some(top), viewport, READER_FIND_BAND, 60.0), FindReveal::Center);
    let bottom = FindBand { top: 300.0, bottom: 660.0 };
    assert_eq!(find_reveal(Some(bottom), viewport, READER_FIND_BAND, 60.0), FindReveal::Center);
    // A block that spans a band may put the hit there: centre.
    let tall = FindBand { top: -100.0, bottom: 1200.0 };
    assert_eq!(find_reveal(Some(tall), viewport, READER_FIND_BAND, 60.0), FindReveal::Center);
    // No measurement or no viewport yet: the safe minimal reveal.
    assert_eq!(find_reveal(None, viewport, READER_FIND_BAND, 60.0), FindReveal::IntoView);
    assert_eq!(find_reveal(Some(safe), 0.0, READER_FIND_BAND, 60.0), FindReveal::IntoView);
    // With the section line on screen the top band grows by its height.
    assert_eq!(find_reveal(Some(top), viewport, READER_FIND_BAND + 30.0, 60.0), FindReveal::Center);
}

#[test]
fn the_top_band_grows_with_the_section_line_and_not_the_notice() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Bands", "# One\n\nText\n");
    assert_eq!(state.find_top_band(), READER_FIND_BAND);
    state
        .section_line
        .publish(SectionLineFrame { segments: vec![SectionSegment { heading: 0, text: "One".to_owned() }] });
    assert_eq!(state.find_top_band(), READER_FIND_BAND + SECTION_LINE_HEIGHT);
    // A notice takes flow space below the article, so it never covers a match.
    state.notice("Something happened");
    assert_eq!(state.find_top_band(), READER_FIND_BAND + SECTION_LINE_HEIGHT);
    state.section_line.reset();
}

#[test]
fn a_revealed_hit_near_the_bottom_edge_is_centred() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Long", READER_MARKDOWN);
    let mut runtime = runtime(state);
    settle(&mut runtime, 4);
    runtime.update(|state, _| state.show_reader_find("Seven point one"));
    runtime.frame(1.0 / 60.0);
    runtime.update(|state, tx| state.reader_find_changed(tx));
    settle(&mut runtime, 150);

    let tab = active_tab(&runtime.state);
    assert_eq!(tab.view.reader_find.matches.len(), 1);
    assert!(tab.view.reader_find.probe.is_none(), "the probe answered");
    let elements = runtime.elements();
    let viewport = elements
        .iter()
        .find(|element| element.key.as_deref() == Some(crate::reader::ARTICLE_SCROLL_KEY))
        .expect("the article viewport")
        .rect;
    let mark = elements.iter().find(|element| element.key.as_deref() == Some("hl-1")).expect("the current hit's paint");
    let centre = mark.rect[1] + mark.rect[3] / 2.0;
    let view_centre = viewport[1] + viewport[3] / 2.0;
    assert!(
        (centre - view_centre).abs() < 1.0,
        "R-19 centres the painted box near an edge: paint centre {centre}, viewport centre {view_centre}"
    );
}

#[test]
fn a_question_mark_typed_in_the_find_field_does_not_open_help() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Quiet", READER_MARKDOWN);
    let mut runtime = runtime(state);
    settle(&mut runtime, 4);
    runtime.update(|state, tx| state.open_reader_find(tx));
    runtime.frame(1.0 / 60.0);

    let question = KeyEvent { key: Key::Text("?".to_owned()), mods: Mods { shift: true, ..Mods::default() } };
    runtime.key(question);
    runtime.frame(1.0 / 60.0);
    runtime.frame(1.0 / 60.0);
    let find = &active_tab(&runtime.state).view.reader_find;
    assert!(runtime.state.help_view().is_none(), "R-11: a text field keeps `?`");
    assert_eq!(find.query.text, "?", "the field typed the character");
}

#[test]
fn regex_reader_find_reuses_editor_semantics_and_maps_source_ranges() {
    let source = "# Alpha 12\n\nAlpha 345 and **alpha 6**.\n\n```rust\nlet alpha = 99;\n```\n";
    let doc = lmdv_md::parse(source);
    let options = FindOptions { case_sensitive: false, whole_word: false, regex: true };
    let hits = find_in_document_with(&doc, r"alpha \d+", &options);
    assert_eq!(hits.len(), 3, "heading, paragraph strongly-styled run and code body: {hits:?}");
    for hit in &hits {
        let slice = &source[hit.clone()];
        assert!(slice.to_lowercase().starts_with("alpha "), "the drawn text, not markers: {slice:?}");
        assert!(!slice.contains('*') && !slice.contains('`'), "markers stay out: {slice:?}");
    }
    assert!(find_in_document_with(&doc, r"(", &options).is_empty(), "an invalid regex yields no hits");
    assert!(find_in_document_with(&doc, r"alpha (\d+)", &options).len() == 3);

    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Regex", source);
    state.show_reader_find(r"alpha \d+");
    let mut tx = Tx::default();
    assert!(state.toggle_reader_find_regex(&mut tx));
    let find = &active_tab(&state).view.reader_find;
    assert!(find.regex && find.error.is_none());
    assert_eq!(find.matches.len(), 3);
    assert_eq!(find.counter(), "1/3");
    assert_eq!(state.reader_highlights(active_tab(&state)).len(), 4, "three Find paints and Current");
    assert!(state.reader_find_next(&mut tx));
    assert_eq!(active_tab(&state).view.reader_find.counter(), "2/3");
    assert!(state.reader_find_prev(&mut tx));
    assert_eq!(active_tab(&state).view.reader_find.counter(), "1/3");

    // An invalid pattern sets the existing find error state, empties the hits
    // and does not panic or paint.
    state.show_reader_find("(");
    let find = &active_tab(&state).view.reader_find;
    assert!(find.error.is_some(), "the regex error is exposed beside the query");
    assert!(find.matches.is_empty());
    assert_eq!(find.counter(), "0/0");
    assert!(state.reader_highlights(active_tab(&state)).is_empty());
    // Turning regex off returns to literal matching with no error.
    assert!(state.toggle_reader_find_regex(&mut tx));
    let find = &active_tab(&state).view.reader_find;
    assert!(!find.regex);
    assert!(find.error.is_none());
}

#[test]
fn whole_word_reader_find_uses_the_editor_boundary_rule() {
    let doc = lmdv_md::parse("Cat scatter cat_cat Cat.\n");
    let options = FindOptions { case_sensitive: false, whole_word: true, regex: false };
    let hits = find_in_document_with(&doc, "cat", &options);
    assert_eq!(hits.len(), 2, "Cat and the final Cat; scatter and cat_cat are not whole words");
    assert_eq!(&doc.source[hits[0].clone()], "Cat");
    assert_eq!(&doc.source[hits[1].clone()], "Cat");

    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Words", "Cat scatter cat_cat Cat.\n");
    state.show_reader_find("cat");
    assert_eq!(active_tab(&state).view.reader_find.matches.len(), 5, "plain find hits embedded words");
    let mut tx = Tx::default();
    assert!(state.toggle_reader_find_whole_word(&mut tx));
    let find = &active_tab(&state).view.reader_find;
    assert!(find.whole_word && find.error.is_none());
    assert_eq!(find.matches.len(), 2);
    assert_eq!(state.reader_highlights(active_tab(&state)).len(), 3, "two hits plus the current duplicate");
}

#[test]
fn front_matter_entries_values_and_invalid_raw_text_are_searchable() {
    let source = "---\ntitle: A quiet page\ntags: [alpha, beta]\n---\n\nBody quiet.\n";
    let doc = lmdv_md::parse(source);
    let options = FindOptions::default();
    let hits = find_in_document_with(&doc, "quiet", &options);
    assert_eq!(hits.len(), 2, "front-matter value and body: {hits:?}");
    assert_eq!(&source[hits[0].clone()], "quiet");
    assert_eq!(hits[0].start, source.find("quiet").expect("the value's source offset"));
    assert_eq!(&source[hits[1].clone()], "quiet");
    let beta = find_in_document_with(&doc, "beta", &options);
    assert_eq!(beta.len(), 1);
    assert_eq!(&source[beta[0].clone()], "beta");
    let key = find_in_document_with(&doc, "title", &options);
    assert_eq!(key.len(), 1, "front-matter keys are entries too");
    assert_eq!(&source[key[0].clone()], "title");

    let list_source = "---\ntags:\n  - alpha\n  - beta\n---\n\nBody.\n";
    let list_doc = lmdv_md::parse(list_source);
    let alpha = find_in_document_with(&list_doc, "alpha", &options);
    assert_eq!(alpha.len(), 1);
    assert_eq!(&list_source[alpha[0].clone()], "alpha");

    let invalid_source = "---\n{not flat}\n---\n\nBody.\n";
    let invalid = lmdv_md::parse(invalid_source);
    let flat = find_in_document_with(&invalid, "flat", &options);
    assert_eq!(flat.len(), 1);
    assert_eq!(&invalid_source[flat[0].clone()], "flat", "invalid raw front matter is drawn verbatim");
}

#[test]
fn generated_toc_labels_are_searchable_without_duplicating_the_heading_hit() {
    let source = "[TOC]\n\n# Intro\n\n## Second section\n";
    let doc = lmdv_md::parse(source);
    let options = FindOptions::default();
    let hits = find_in_document_with(&doc, "Second section", &options);
    assert_eq!(hits.len(), 1, "one heading hit, not a second TOC copy: {hits:?}");
    assert_eq!(&source[hits[0].clone()], "Second section");

    // The TOC label drops an inline object's marker, so its drawn copy has a
    // distinct spelling from the heading's inline text.
    let object_source = "[TOC]\n\n# A ![dot](./dot.png) B\n";
    let object_doc = lmdv_md::parse(object_source);
    let label_hits = find_in_document_with(&object_doc, "A  B", &options);
    assert_eq!(label_hits.len(), 1, "the generated label is searched: {label_hits:?}");
    let slice = &object_source[label_hits[0].clone()];
    assert!(slice.starts_with("A ") && slice.ends_with(" B"), "{slice:?}");
}

#[test]
fn custom_callout_titles_are_searchable_with_source_ranges() {
    let source = "> [!NOTE] Custom title\n> Body text.\n";
    let doc = lmdv_md::parse(source);
    let options = FindOptions::default();
    let hits = find_in_document_with(&doc, "Custom", &options);
    assert_eq!(hits.len(), 1);
    assert_eq!(&source[hits[0].clone()], "Custom");
    let title = find_in_document_with(&doc, "Custom title", &options);
    assert_eq!(title.len(), 1);
    assert_eq!(&source[title[0].clone()], "Custom title");

    let lower_source = "> [!tip] A Caring Title\n> body\n";
    let lower_doc = lmdv_md::parse(lower_source);
    let caring = find_in_document_with(&lower_doc, "caring", &options);
    assert_eq!(caring.len(), 1);
    assert_eq!(&lower_source[caring[0].clone()], "Caring");
}

#[test]
fn inline_and_display_math_tex_are_searchable_and_map_to_source() {
    let source = "Inline $E = mc^2$ end.\n\n$$\n\\sqrt{2} + x\n$$\n\n```math\ny = z\n```\n";
    let doc = lmdv_md::parse(source);
    let options = FindOptions::default();
    for (query, expected) in [("mc", "mc"), (r"\sqrt", "\\sqrt"), ("y = z", "y = z")] {
        let hits = find_in_document_with(&doc, query, &options);
        assert_eq!(hits.len(), 1, "{query}: {hits:?}");
        assert_eq!(&source[hits[0].clone()], expected, "{query}");
    }

    let spaced = lmdv_md::parse("Inline $ E = mc^2 $ end.\n");
    let hits = find_in_document_with(&spaced, "mc", &options);
    assert_eq!(hits.len(), 1);
    assert_eq!(&spaced.source[hits[0].clone()], "mc", "trimmed TeX maps to its exact body bytes");

    let repeated = lmdv_md::parse("x then $ x + 1 $ and x.\n");
    let hits = find_in_document_with(&repeated, "x", &options);
    assert_eq!(hits.len(), 3, "both prose x's and the formula x are separate hits: {hits:?}");
    let formula_hits: Vec<&str> = hits.iter().map(|range| &repeated.source[range.clone()]).collect();
    assert_eq!(formula_hits, ["x", "x", "x"]);
    assert!(hits[1].start > repeated.source.find("then").unwrap(), "the formula hit is inside the formula: {hits:?}");
}

#[test]
fn mermaid_source_is_searchable_and_maps_to_source() {
    let source = "```mermaid\nflowchart LR\nA-->B\n```\n";
    let doc = lmdv_md::parse(source);
    let options = FindOptions::default();
    let flow = find_in_document_with(&doc, "flowchart LR", &options);
    assert_eq!(flow.len(), 1);
    assert_eq!(&source[flow[0].clone()], "flowchart LR");
    let arrow = find_in_document_with(&doc, "A-->B", &options);
    assert_eq!(arrow.len(), 1);
    assert_eq!(&source[arrow[0].clone()], "A-->B");
}

#[test]
fn raw_html_source_and_content_are_searchable() {
    let source = "<div class=\"box\">Hello <b>world</b></div>\n\nBody world.\n";
    let doc = lmdv_md::parse(source);
    let options = FindOptions::default();
    let hits = find_in_document_with(&doc, "world", &options);
    assert_eq!(hits.len(), 2, "raw HTML content and the body: {hits:?}");
    assert_eq!(&source[hits[0].clone()], "world");
    assert_eq!(&source[hits[1].clone()], "world");
    let attr = find_in_document_with(&doc, "box", &options);
    assert_eq!(attr.len(), 1, "raw HTML source is searched too");
    assert_eq!(&source[attr[0].clone()], "box");
}

#[test]
fn regex_and_case_sensitive_matches_span_styled_runs_within_one_inline() {
    let source = "Strong **alpha** and *beta*.\n\nLink [alpha beta](https://example.com/secret).\n";
    let doc = lmdv_md::parse(source);
    let regex = FindOptions { regex: true, ..FindOptions::default() };
    let hits = find_in_document_with(&doc, r"Strong\s+\w+\s+and\s+\w+", &regex);
    assert_eq!(hits.len(), 1, "{hits:?}");
    let slice = &source[hits[0].clone()];
    assert!(slice.starts_with("Strong") && slice.ends_with("beta"), "{slice:?}");
    assert!(!slice.contains("secret"), "markers and destinations stay out of the match text: {slice:?}");

    let link = find_in_document_with(&doc, r"alpha\s+beta", &regex);
    assert_eq!(link.len(), 1);
    assert_eq!(&source[link[0].clone()], "alpha beta");

    let case_sensitive = FindOptions { case_sensitive: true, ..FindOptions::default() };
    let across = find_in_document_with(&doc, "Strong alpha and beta", &case_sensitive);
    assert_eq!(across.len(), 1, "literal case-sensitive matching also spans runs: {across:?}");
    let slice = &source[across[0].clone()];
    assert!(slice.starts_with("Strong") && slice.ends_with("beta"), "{slice:?}");
    assert!(find_in_document_with(&doc, "strong alpha and beta", &case_sensitive).is_empty());

    let whole_word = FindOptions { whole_word: true, ..FindOptions::default() };
    let word_doc = lmdv_md::parse("**cat**s and **cat**!\n");
    let words = find_in_document_with(&word_doc, "cat", &whole_word);
    assert_eq!(words.len(), 1, "whole-word boundaries follow the drawn text across runs: {words:?}");
    assert_eq!(&word_doc.source[words[0].clone()], "cat");
}

#[test]
fn zero_length_regex_hits_are_skipped_and_invalid_patterns_and_malformed_sources_are_safe() {
    let doc = lmdv_md::parse("aaa bbb\n\n## One\n");
    let regex = FindOptions { regex: true, ..FindOptions::default() };
    assert!(find_in_document_with(&doc, "^", &regex).is_empty(), "zero-length matches are skipped");
    let hits = find_in_document_with(&doc, "a*", &regex);
    assert_eq!(hits.len(), 1);
    assert_eq!(&doc.source[hits[0].clone()], "aaa", "only the non-empty match remains");
    assert!(find_in_document_with(&doc, "(", &regex).is_empty(), "an invalid regex yields no hits");

    for source in ["---\n{odd}\n---", "$$\n\\", "```mermaid\n", "<div><span>", "[TOC]\n\n# A $x$"] {
        let doc = lmdv_md::parse(source);
        let _ = find_in_document_with(&doc, "x", &FindOptions::default());
        let _ = find_in_document_with(&doc, ".*", &regex);
        let _ = find_in_document_with(&doc, "(", &regex);
    }
}

#[test]
fn the_case_toggle_button_toggles_state_refreshes_hits_and_stays_per_tab() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    let first = state.open_synthetic("Case", "Cat cat CAT\n");
    state.show_reader_find("cat");
    assert_eq!(active_tab(&state).view.reader_find.matches.len(), 3);

    let mut runtime = runtime(state);
    runtime.frame(0.0);
    let elements = runtime.elements();
    assert!(has_key(&elements, "reader-find-case"), "the case toggle is drawn in the reading find bar");
    let (x, y) = runtime.find("reader-find-case").expect("the reader-find-case button");
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(1.0 / 60.0);

    let find = &active_tab(&runtime.state).view.reader_find;
    assert!(find.case_sensitive);
    assert_eq!(find.matches.len(), 1, "only the lowercase `cat` matches");
    assert_eq!(find.counter(), "1/1");
    let elements = runtime.elements();
    let button = elements
        .iter()
        .find(|element| element.key.as_deref() == Some("reader-find-case"))
        .expect("the case toggle is still drawn");
    assert_eq!(button.expanded, Some(true), "the toggle shows its pressed state");

    let mut tx = Tx::default();
    assert!(runtime.state.toggle_reader_find_case(&mut tx));
    assert_eq!(active_tab(&runtime.state).view.reader_find.matches.len(), 3);
    assert!(!active_tab(&runtime.state).view.reader_find.case_sensitive);

    runtime.state.open_synthetic("Other", "Cat cat CAT\n");
    runtime.state.show_reader_find("cat");
    assert!(!active_tab(&runtime.state).view.reader_find.case_sensitive, "the new tab starts case-insensitive");
    assert!(runtime.state.activate_tab(first));
    assert!(!active_tab(&runtime.state).view.reader_find.case_sensitive, "the first tab kept its own state");
    assert_eq!(active_tab(&runtime.state).view.reader_find.matches.len(), 3);
}

#[test]
fn the_reader_bar_draws_the_regex_and_whole_word_toggles_and_the_error() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    state.open_synthetic("Find UI", "# Alpha\n\nAlpha beta.\n");
    state.show_reader_find("(");
    let mut tx = Tx::default();
    assert!(state.toggle_reader_find_regex(&mut tx));
    let elements = render(state);
    assert!(has_key(&elements, "reader-find-whole-word"));
    assert!(has_key(&elements, "reader-find-regex"));
    assert!(has_key(&elements, "reader-find-error"));
    let error = text_at(&elements, "reader-find-error").expect("the find error text");
    assert!(!error.is_empty(), "the invalid regex shows its error state");
}
