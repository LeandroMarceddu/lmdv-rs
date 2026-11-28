//! T-17's all-tabs list: the strip's ⌄ control.
//!
//! The kit strip scrolls with a linear fade at each edge and keeps its own
//! wheel axis, but it does not say whether it overflowed. The app predicts
//! overflow before the new tab has a laid-out width (from the strip width and
//! the kit's shrink-then-scroll floor, which still holds with measured names)
//! and also measures the two rows the kit lays out — the horizontal scroll
//! viewport (`tabs-scroll`) and the tabs inside it (`tabs-list`) — so the ⌄ is
//! present on the first eligible frame.
//!
//! A plain vertical wheel over the strip is translated to horizontal scroll
//! (T-17): the handler consumes the delta and asks `Tx::scroll_to_x` to move
//! the strip by it. The live x follows the viewport's actual offset (read from
//! where the tabs row was laid out and where it drew); Shift, horizontal,
//! precise and modified wheels are left on the kit's native path.
//!
//! The list itself is a kit `Menu` (`view::tab_list_button`): every tab with
//! the active one marked ●, a file's folder as its hint, then New tab. Choosing
//! a tab activates it and closes the list; New tab appends a start page, as the
//! original's list does (`src/tabs/strip.ts:796-815`).

use std::fmt;

use rune::{Cx, Live, Mods, PhysicalKeyCode, Tx, WheelEvent};

use crate::window::WindowState;

/// The ⌄ button's element key.
pub const TAB_LIST_BUTTON_KEY: &str = "tab-list-button";
/// The list menu's key.
pub const TAB_LIST_MENU_KEY: &str = "tab-list-menu";
/// The tab strip's scroll viewport, as the kit names it.
pub const TAB_STRIP_SCROLL_KEY: &str = "tabs-scroll";
/// The tab strip's list row, as the kit names it.
pub const TAB_STRIP_LIST_KEY: &str = "tabs-list";

/// Sub-pixel slack when comparing the tabs' width with their viewport.
pub const STRIP_OVERFLOW_SLACK: f32 = 0.5;

/// The kit's horizontal strip defaults (`TabOverflow::HORIZONTAL_DEFAULT`).
/// Mirrored here so overflow can be predicted on the frame a tab is added,
/// before the kit has laid out that tab's width (T-17).
pub const TAB_GAP: f32 = 6.0;
pub const TAB_MIN_WIDTH: f32 = 28.0;
pub const TAB_TRAILING_WIDTH: f32 = 28.0;

/// Predicts strip overflow from the tab count and the strip's width, using the
/// kit's `ShrinkThenScroll` floor: every tab is at least 28 pt, so the strip
/// certainly scrolls once even those minima cannot fit. T-01's measured names
/// only make tabs wider, so this stays a conservative first-frame prediction;
/// the laid-out rows confirm any earlier overflow the next frame. The width
/// comes from the last layout (the view cannot read the frame it is building),
/// but it does not change when a tab is added, so a ⌄ becomes visible on that
/// first frame rather than one frame late.
pub(crate) fn strip_will_overflow(strip_width: Option<f32>, tab_count: usize) -> bool {
    let Some(strip_width) = strip_width else {
        return false;
    };
    // The kit subtracts the trailing action (28 pt) and one gap from what the
    // tabs share, then needs 28 pt plus a gap for each of them.
    let available = strip_width - TAB_TRAILING_WIDTH - TAB_GAP;
    let needed = TAB_MIN_WIDTH * tab_count as f32 + TAB_GAP * tab_count.saturating_sub(1) as f32;
    available <= needed + STRIP_OVERFLOW_SLACK
}

/// Whether the tabs overflow their strip, from the laid-out widths of the
/// previous frame (T-17).
///
/// T-01 gives the kit the measured strip width and a per-name width policy, so
/// tabs start at their titles' widths (224 points at most) and give way
/// together to the kit's 28-point minimum. The strip scrolls only once even the
/// minimum widths do not fit; overflow therefore means the list's measured
/// width is wider than the scroll viewport's. Both widths include the reading
/// time a tab shows and the actions after the last tab.
pub fn strip_overflows(scroll: Option<[f32; 2]>, list: Option<[f32; 2]>) -> bool {
    match (scroll, list) {
        (Some(scroll), Some(list)) => list[0] > scroll[0] + STRIP_OVERFLOW_SLACK,
        // The first frame has no layout; the next one does.
        _ => false,
    }
}

/// The all-tabs list's open flag and the strip's live horizontal offset (T-17).
pub struct TabListState {
    open: bool,
    /// Where the strip's scroll viewport is, kept in step with the drawn tabs
    /// row. A `Live` so the wheel handler can read and advance it without
    /// committing a view just to scroll.
    strip_x: Live<f32>,
}

impl Default for TabListState {
    fn default() -> Self {
        Self { open: false, strip_x: Live::new(0.0) }
    }
}

impl fmt::Debug for TabListState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TabListState").field("open", &self.open).field("strip_x", &self.strip_x.get()).finish()
    }
}

impl WindowState {
    /// Whether the ⌄ list is showing.
    pub fn tab_list_is_open(&self) -> bool {
        self.tab_list.open
    }

    /// Opens the ⌄ list under its button.
    pub fn open_tab_list(&mut self) {
        self.tab_list.open = true;
    }

    /// Closes the ⌄ list (Escape, an outside press, or a choice).
    pub fn close_tab_list(&mut self) {
        self.tab_list.open = false;
    }

    /// The ⌄ button's press: shows the list, or puts it away.
    pub fn toggle_tab_list(&mut self) {
        self.tab_list.open = !self.tab_list.open;
    }

    /// Reveals the active tab in the strip, after a key or the list moved the
    /// front tab (T-08/T-10/T-17): the strip scrolls it into its viewport.
    pub(crate) fn reveal_active_tab(&self, tx: &mut Tx) {
        if let Some(tab) = self.active_tab() {
            tx.scroll_into_view_in(TAB_STRIP_SCROLL_KEY, format!("t-{}", tab.id));
        }
    }

    /// T-17: a plain, non-precise vertical wheel over the strip scrolls it
    /// horizontally. Every other wheel (Shift, horizontal-dominant, trackpad
    /// precise, touch or modified) is declined so the kit's native path keeps
    /// it: horizontal wheels and Shift wheels are its own gestures, and Ctrl
    /// wheels are zoom.
    pub(crate) fn strip_wheel(&mut self, event: WheelEvent, tx: &mut Tx) -> bool {
        if event.touch || event.precise || event.mods != Mods::default() {
            return false;
        }
        if event.dx.abs() >= event.dy.abs() || event.dy == 0.0 {
            return false;
        }
        let x = (self.tab_list.strip_x.get() + event.dy).max(0.0);
        self.tab_list.strip_x.set(x);
        tx.scroll_to_x(TAB_STRIP_SCROLL_KEY, x);
        // Scrolling is a live change, not a new view: the kit's strip stays
        // built, and the scroll lands in this frame.
        tx.live_only();
        true
    }

    /// Keeps the live x honest when the kit moves the strip itself (a reveal,
    /// drag auto-scroll, or a native wheel). `Cx::layout` reports the list as
    /// if no viewport were scrolled; `Cx::window_layout` reports where it drew,
    /// so their x difference is the viewport's current horizontal offset.
    pub(crate) fn sync_strip_x(&self, cx: &Cx<WindowState>) {
        let laid_out = cx.layout_with(TAB_STRIP_LIST_KEY, |rect| rect[0]);
        let drawn = cx.window_layout_with(TAB_STRIP_LIST_KEY, |rect| rect[0]);
        if let (Some(laid_out), Some(drawn)) = (laid_out, drawn) {
            self.tab_list.strip_x.set(laid_out - drawn);
        }
    }
}

/// The tab number a physical digit key names, for T-09's layout rule.
///
/// The original reads `KeyboardEvent.code` (`Digit1`…`Digit9`), so AZERTY's
/// Ctrl+& selects the first tab; the numpad counts only while Num Lock makes
/// it type a digit, which Rune reports as a `Command` character instead, so
/// it is not read here. Rune has no `keyCode` fallback: a backend that names
/// neither a `Command` digit nor a physical key cannot select a tab.
pub(crate) fn physical_digit(code: PhysicalKeyCode) -> Option<usize> {
    use PhysicalKeyCode as Key;
    Some(match code {
        Key::Digit1 => 1,
        Key::Digit2 => 2,
        Key::Digit3 => 3,
        Key::Digit4 => 4,
        Key::Digit5 => 5,
        Key::Digit6 => 6,
        Key::Digit7 => 7,
        Key::Digit8 => 8,
        Key::Digit9 => 9,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use rune::{Env, Runtime};
    use tempfile::TempDir;

    use super::*;
    use crate::window::WindowState;

    fn window(temp: &TempDir) -> WindowState {
        WindowState::new(crate::test_support::shared(temp))
    }

    /// Enough tabs that even the kit's 28-point minimum does not fit a
    /// 1280-point strip: 44 × 34 - 6 = 1490 points, past its 1264.
    fn crowded(state: &mut WindowState) {
        for index in 1..=44 {
            state.open_synthetic(&format!("Note {index}"), &format!("# Note {index}\n\nBody.\n"));
        }
    }

    fn click(runtime: &mut Runtime<WindowState>, key: &str) {
        let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("no element {key}"));
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
    }

    #[test]
    fn the_kit_shrink_rule_predicts_overflow_before_the_new_tab_is_laid_out() {
        assert!(!strip_will_overflow(Some(1280.0), 2), "two tabs fit");
        assert!(strip_will_overflow(Some(1280.0), 44), "44 tabs need 1490 pt");
        assert!(!strip_will_overflow(Some(1280.0), 36), "36 tabs need 1222 pt");
        assert!(!strip_will_overflow(None, 44), "no strip width yet");
    }

    #[test]
    fn plain_wheels_are_consumed_and_other_wheels_are_declined() {
        use rune::Mods;
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let mut tx = Tx::default();
        assert!(state.strip_wheel(WheelEvent::new(0.0, 120.0), &mut tx), "plain vertical wheel");
        assert_eq!(state.tab_list.strip_x.get(), 120.0);
        assert!(!state.strip_wheel(WheelEvent::new(120.0, 0.0), &mut tx), "horizontal is the kit's");
        assert!(!state.strip_wheel(WheelEvent::new(0.0, 120.0).precise(true), &mut tx), "trackpad is precise");
        assert!(
            !state.strip_wheel(WheelEvent::new(0.0, 120.0).mods(Mods { shift: true, ..Mods::default() }), &mut tx),
            "Shift+wheel is the kit's"
        );
        assert!(!state.strip_wheel(WheelEvent::new(0.0, 0.0), &mut tx), "no delta");
        assert_eq!(state.tab_list.strip_x.get(), 120.0, "declined wheels did not move the live x");
    }

    #[test]
    fn a_plain_wheel_scrolls_the_crowded_strip_horizontally() {
        use rune::WheelEvent;
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        crowded(&mut state);
        let mut runtime = Runtime::new(state, crate::view::view, (1280.0, 900.0), Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        let (x, y) = runtime.find(TAB_STRIP_SCROLL_KEY).expect("the strip viewport");
        runtime.wheel_event(WheelEvent::new(0.0, 120.0).at(x, y));
        runtime.frame(2.0 / 60.0);
        assert!(runtime.state.tab_list.strip_x.get() >= 119.0, "the live x followed the wheel");
        let list = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(TAB_STRIP_LIST_KEY))
            .expect("the tabs row");
        assert!(list.scrolled[0] >= 1.0, "the tabs moved along the viewport: {:?}", list.scrolled);
    }

    #[test]
    fn the_list_overflows_only_past_the_viewport() {
        assert!(!strip_overflows(Some([600.0, 28.0]), Some([600.0, 28.0])), "the tabs fit");
        assert!(!strip_overflows(Some([600.0, 28.0]), Some([540.0, 28.0])), "a shorter list fits");
        assert!(strip_overflows(Some([600.0, 28.0]), Some([601.0, 28.0])), "a wider list scrolls");
        assert!(!strip_overflows(None, Some([601.0, 28.0])), "the first frame has no layout");
        assert!(!strip_overflows(Some([600.0, 28.0]), None));
    }

    #[test]
    fn the_button_toggles_the_list() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        assert!(!state.tab_list_is_open());
        state.toggle_tab_list();
        assert!(state.tab_list_is_open());
        state.close_tab_list();
        assert!(!state.tab_list_is_open());
        state.open_tab_list();
        assert!(state.tab_list_is_open());
    }

    #[test]
    fn physical_digits_name_one_to_nine_and_nothing_else() {
        assert_eq!(physical_digit(PhysicalKeyCode::Digit1), Some(1));
        assert_eq!(physical_digit(PhysicalKeyCode::Digit9), Some(9));
        assert_eq!(physical_digit(PhysicalKeyCode::Digit0), None);
        assert_eq!(physical_digit(PhysicalKeyCode::Numpad1), None, "Num Lock decides a numpad digit");
        assert_eq!(physical_digit(PhysicalKeyCode::KeyQ), None);
    }

    #[test]
    fn the_button_appears_only_when_the_tabs_overflow() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("One", "# One\n");
        let mut runtime = Runtime::new(state, crate::view::view, (1280.0, 900.0), Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find(TAB_LIST_BUTTON_KEY).is_none(), "two tabs fit: no ⌄");

        runtime.update(|state, _| crowded(state));
        // The ⌄ must be there on the first frame with the crowded tabs, not
        // one frame after their new width has been laid out.
        runtime.frame(2.0 / 60.0);
        assert!(runtime.find(TAB_LIST_BUTTON_KEY).is_some(), "the crowded strip shows ⌄ at once");
        runtime.frame(3.0 / 60.0);
        assert!(runtime.find(TAB_LIST_BUTTON_KEY).is_some(), "the crowded strip keeps ⌄");
    }

    #[test]
    fn choosing_a_tab_from_the_list_activates_it_and_closes_the_list() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        crowded(&mut state);
        state.activate_index(2);
        let mut runtime = Runtime::new(state, crate::view::view, (1280.0, 900.0), Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        click(&mut runtime, TAB_LIST_BUTTON_KEY);
        runtime.frame(2.0 / 60.0);
        assert!(runtime.state.tab_list_is_open());
        assert!(runtime.find(&format!("{TAB_LIST_MENU_KEY}-item0")).is_some());

        let marks =
            runtime.elements().into_iter().filter(|element| element.text.as_deref() == Some("\u{25cf}")).count();
        assert_eq!(marks, 1, "exactly the front tab is marked ●");

        click(&mut runtime, &format!("{TAB_LIST_MENU_KEY}-item0"));
        assert_eq!(runtime.state.active_index(), 0);
        assert!(!runtime.state.tab_list_is_open(), "the choice closes the list");
        assert!(runtime.find(&format!("{TAB_LIST_MENU_KEY}-menu")).is_none());
    }

    #[test]
    fn escape_closes_the_list() {
        use rune::{Key, KeyEvent, Mods};
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        crowded(&mut state);
        state.activate_index(1);
        let mut runtime = Runtime::new(state, crate::view::view, (1280.0, 900.0), Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        click(&mut runtime, TAB_LIST_BUTTON_KEY);
        runtime.frame(2.0 / 60.0);
        assert!(runtime.state.tab_list_is_open());
        runtime.key(KeyEvent { key: Key::Escape, mods: Mods::default() });
        runtime.frame(3.0 / 60.0);
        assert!(!runtime.state.tab_list_is_open(), "Escape closes the list");
        assert!(runtime.find(&format!("{TAB_LIST_MENU_KEY}-menu")).is_none());
        assert_eq!(runtime.state.active_index(), 1, "closing changed no tab");
    }

    #[test]
    fn file_tabs_show_their_folder_and_new_tab_appends_a_start_page() {
        let temp = TempDir::new().unwrap();
        let folder = temp.path().join("notes");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("one.md");
        std::fs::write(&path, "# One\n").unwrap();
        let mut state = window(&temp);
        state.open_path(path);
        // T-01: measured tabs fit seven names comfortably; use enough tabs that
        // the strip really overflows and the ⌄ list is built.
        for index in 1..=24 {
            state.open_synthetic(&format!("Note {index}"), &format!("# Note {index}\n\nBody.\n"));
        }
        state.activate_index(0);
        state.open_tab_list();
        let mut runtime = Runtime::new(state, crate::view::view, (1280.0, 900.0), Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        runtime.frame(2.0 / 60.0);

        let hint = folder.display().to_string();
        let elements = runtime.elements();
        assert!(
            elements.iter().any(|element| element.key.as_deref() == Some("description")
                && element.text.as_deref() == Some(hint.as_str())),
            "the file's folder is its hint"
        );
        let new_tab = elements
            .iter()
            .find(|element| element.role == "menuitem" && element.label.as_deref() == Some("New tab"))
            .and_then(|element| element.key.clone())
            .expect("the New tab item");

        let tabs = runtime.state.tabs().len();
        click(&mut runtime, &new_tab);
        assert_eq!(runtime.state.tabs().len(), tabs + 1, "New tab appended");
        assert!(runtime.state.active_tab().is_some_and(|tab| tab.is_start()));
        assert!(!runtime.state.tab_list_is_open());
    }
}
