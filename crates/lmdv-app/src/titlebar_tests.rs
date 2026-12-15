//! Tests for lmdv's 32 pt client-side titlebar.

use rune::{ElementInfo, Env, Runtime, WindowActions, WindowManagerState};
use tempfile::TempDir;

use crate::test_support;
use crate::titlebar::{
    TITLEBAR_HEIGHT, TitleAlignment, TitleSource, TitlebarPlatform, caption_enabled, current_platform,
    linux_frame_forced, maximize_glyph, title_text, titlebar_plan,
};
use crate::view::{PRESENTATION_KEY, scene_presentation, scene_reader, view};
use crate::window::WindowState;

fn window(temp: &TempDir) -> WindowState {
    WindowState::new(test_support::shared(temp))
}

fn runtime_for(state: WindowState) -> Runtime<WindowState> {
    Runtime::new(state, view, (1100.0, 760.0), Env::new(true, 1.0))
}

fn render(state: WindowState) -> Vec<ElementInfo> {
    let mut runtime = runtime_for(state);
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime.elements()
}

fn has_key(elements: &[ElementInfo], key: &str) -> bool {
    elements.iter().any(|element| element.key.as_deref() == Some(key) && !element.exiting)
}

fn element<'a>(elements: &'a [ElementInfo], key: &str) -> &'a ElementInfo {
    elements
        .iter()
        .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
        .unwrap_or_else(|| panic!("no live element {key}"))
}

fn click(runtime: &mut Runtime<WindowState>, key: &str) {
    let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("no element {key}"));
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.0);
    runtime.frame(0.0);
}

fn a11y<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if node.get("key").and_then(|value| value.as_str()) == Some(key) {
        return Some(node);
    }
    node.get("children")?.as_array()?.iter().find_map(|child| a11y(child, key))
}

fn a11y_actions(node: &serde_json::Value) -> Vec<&str> {
    node.get("actions")
        .and_then(|value| value.as_array())
        .map(|actions| actions.iter().filter_map(|action| action.as_str()).collect())
        .unwrap_or_default()
}

#[test]
fn titlebar_plans_cover_windows_linux_and_macos() {
    // Windows: mark + title left, Rune's caption cluster reserved at the trailing edge.
    let windows = titlebar_plan(TitlebarPlatform::Windows, 138.0, 70.0);
    assert_eq!(windows.title_source, TitleSource::WindowTitle);
    assert_eq!(windows.title_alignment, TitleAlignment::Leading);
    assert!(windows.app_mark, "Windows shows the app mark");
    assert!(!windows.app_captions, "Rune keeps the Windows caption cluster");
    assert_eq!(windows.leading_inset, 0.0);
    assert_eq!(windows.trailing_inset, 138.0);

    // Linux: mark + title left, the app draws the flat caption buttons itself.
    let linux = titlebar_plan(TitlebarPlatform::Linux, 138.0, 70.0);
    assert_eq!(linux.title_source, TitleSource::WindowTitle);
    assert_eq!(linux.title_alignment, TitleAlignment::Leading);
    assert!(linux.app_mark);
    assert!(linux.app_captions);
    assert_eq!(linux.leading_inset, 0.0);
    assert_eq!(linux.trailing_inset, 0.0);

    // macOS: no mark, no inset from Rune's caption cluster, active tab title centred
    // between matching traffic-light spacers.
    let macos = titlebar_plan(TitlebarPlatform::MacOs, 138.0, 70.0);
    assert_eq!(macos.title_source, TitleSource::ActiveTabTitle);
    assert_eq!(macos.title_alignment, TitleAlignment::Centered);
    assert!(!macos.app_mark, "macOS has no app mark in the title row");
    assert!(!macos.app_captions, "macOS keeps its native traffic lights");
    assert_eq!(macos.leading_inset, 70.0);
    assert_eq!(macos.trailing_inset, 70.0, "matching trailing spacer keeps the title window-centred");

    // Bad inset values clamp to zero.
    assert_eq!(titlebar_plan(TitlebarPlatform::Windows, -4.0, 0.0).trailing_inset, 0.0);
    assert_eq!(titlebar_plan(TitlebarPlatform::MacOs, 0.0, f32::NAN).leading_inset, 0.0);
}

#[test]
fn title_text_uses_the_window_title_off_macos_and_the_active_tab_on_macos() {
    for platform in [TitlebarPlatform::Windows, TitlebarPlatform::Linux] {
        let plan = titlebar_plan(platform, 0.0, 0.0);
        assert_eq!(
            title_text(plan.title_source, "\u{2022} \u{201c}notes.md\u{201d} \u{2014} lmdv", Some("notes")),
            "\u{2022} \u{201c}notes.md\u{201d} \u{2014} lmdv",
            "{platform:?} keeps the exact localized window title"
        );
    }
    let plan = titlebar_plan(TitlebarPlatform::MacOs, 0.0, 70.0);
    assert_eq!(plan.title_source, TitleSource::ActiveTabTitle);
    assert_eq!(title_text(plan.title_source, "\u{201c}notes.md\u{201d} \u{2014} lmdv", Some("notes.md")), "notes.md");
    assert_eq!(title_text(plan.title_source, "lmdv", None), "lmdv", "a start page reads lmdv");
    assert_eq!(title_text(plan.title_source, "lmdv", Some("")), "lmdv");
}

#[test]
fn caption_helpers_match_the_platform_rules() {
    assert_eq!(
        current_platform(),
        if cfg!(target_os = "macos") {
            TitlebarPlatform::MacOs
        } else if cfg!(target_os = "windows") {
            TitlebarPlatform::Windows
        } else {
            TitlebarPlatform::Linux
        }
    );
    assert!(caption_enabled(None), "None means enabled");
    assert!(caption_enabled(Some(true)));
    assert!(!caption_enabled(Some(false)));
    assert!(linux_frame_forced(Some("0")), "RUNE_LINUX_FRAME=0 keeps the native frame");
    assert!(!linux_frame_forced(Some("1")));
    assert!(!linux_frame_forced(Some("")));
    assert!(!linux_frame_forced(None));
    assert_eq!(maximize_glyph(false).name, "lmdv-window-maximize");
    assert_eq!(maximize_glyph(true).name, "lmdv-window-restore");
    assert_ne!(maximize_glyph(false).name, maximize_glyph(true).name);
}

#[test]
fn the_linux_titlebar_is_a_32_pt_row_with_mark_title_and_three_caption_buttons() {
    lmdv_i18n::with_locale("en", || {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_reader(&mut state);
        let expected_title = state.window_title();
        let elements = render(state);

        let bar = element(&elements, "window-titlebar");
        assert_eq!(bar.rect[1], 0.0, "the titlebar starts at the window top: {:?}", bar.rect);
        assert!((bar.rect[3] - TITLEBAR_HEIGHT).abs() < 0.5, "the row is 32 pt tall: {:?}", bar.rect);
        assert!((bar.rect[2] - 1100.0).abs() < 1.0, "the row spans the window: {:?}", bar.rect);
        let kit_root = element(&elements, "kit-root");
        assert_eq!(kit_root.rect, [0.0, 0.0, 1100.0, 760.0], "kit-root keeps the full-window origin");
        let spacer = element(&elements, "window-titlebar-spacer");
        assert_eq!(spacer.rect, [0.0, 0.0, 1100.0, TITLEBAR_HEIGHT], "content reserves the title row");
        let shell = element(&elements, "shell");
        assert!(
            (shell.rect[1] - TITLEBAR_HEIGHT).abs() < 0.5,
            "the content shell starts under the title row: {:?}",
            shell.rect
        );
        assert!(
            (shell.rect[3] - (760.0 - TITLEBAR_HEIGHT)).abs() < 1.0,
            "the content shell gets the remaining height: {:?}",
            shell.rect
        );
        assert!(
            bar.path.starts_with(&format!("{}/", kit_root.path)),
            "the title row is a kit-root top layer: {} under {}",
            bar.path,
            kit_root.path
        );

        let mark = element(&elements, "window-app-mark");
        assert_eq!(mark.rect[2], 16.0, "the app mark is 16 pt: {:?}", mark.rect);
        assert_eq!(mark.rect[3], 16.0);

        let title = element(&elements, "window-title");
        assert_eq!(title.text.as_deref(), Some(expected_title.as_str()), "the title follows window_title()");
        let style = title.text_style.as_ref().expect("the title has a text style");
        assert_eq!(style.size, 12.0);
        assert_eq!(style.weight, 600.0);
        assert!(title.truncate, "the title truncates rather than pushing the captions");

        for (key, label) in [
            ("window-caption-minimize", lmdv_i18n::t!("window.minimize")),
            ("window-caption-maximize", lmdv_i18n::t!("window.maximize")),
            ("window-caption-close", lmdv_i18n::t!("window.close")),
        ] {
            let button = element(&elements, key);
            assert_eq!(button.role, "button", "{key}");
            assert!(!button.focusable, "{key} is not a tab stop");
            assert_eq!(button.label.as_deref(), Some(label), "{key}'s localized label");
            assert!((button.rect[2] - 46.0).abs() < 0.5, "{key} is 46 pt wide: {:?}", button.rect);
            assert!((button.rect[3] - TITLEBAR_HEIGHT).abs() < 0.5, "{key} is 32 pt tall: {:?}", button.rect);
        }
        let minimize = element(&elements, "window-caption-minimize").rect;
        let maximize = element(&elements, "window-caption-maximize").rect;
        let close = element(&elements, "window-caption-close").rect;
        assert!(minimize[0] < maximize[0] && maximize[0] < close[0], "minimize, maximize, close left to right");
        assert!((close[0] + close[2] - 1100.0).abs() < 1.0, "the caption cluster is flush with the trailing edge");
        for (button_key, symbol_key) in [
            ("window-caption-minimize", "window-caption-symbol-minimize"),
            ("window-caption-maximize", "window-caption-symbol-maximize"),
            ("window-caption-close", "window-caption-symbol-close"),
        ] {
            let button = element(&elements, button_key).rect;
            let symbol = element(&elements, symbol_key).rect;
            assert!(
                ((symbol[0] + symbol[2] / 2.0) - (button[0] + button[2] / 2.0)).abs() < 0.75
                    && ((symbol[1] + symbol[3] / 2.0) - (button[1] + button[3] / 2.0)).abs() < 0.75,
                "{symbol_key} is centered in {button_key}: symbol {symbol:?}, button {button:?}"
            );
        }
    });
}

#[test]
fn the_title_follows_window_title_including_the_dirty_dot() {
    lmdv_i18n::with_locale("en", || {
        let temp = TempDir::new().unwrap();

        let state = window(&temp);
        assert_eq!(state.window_title(), "lmdv");
        let elements = render(state);
        assert_eq!(element(&elements, "window-title").text.as_deref(), Some("lmdv"), "a start page reads lmdv");

        let mut state = window(&temp);
        state.open_synthetic("Draft", "text");
        let expected = state.window_title();
        assert_eq!(expected, "\u{201c}Draft\u{201d} \u{2014} lmdv");
        let elements = render(state);
        assert_eq!(element(&elements, "window-title").text.as_deref(), Some(expected.as_str()));

        let mut state = window(&temp);
        let tab = state.open_synthetic("Draft", "text");
        let doc = state.tab(tab).and_then(crate::window::Tab::document).cloned().expect("the document");
        doc.apply(0..4, "changed");
        state.sync_tab_dirty(&doc);
        let expected = state.window_title();
        assert!(expected.starts_with('\u{2022}'), "the dirty dot is in the window title: {expected}");
        let elements = render(state);
        assert_eq!(element(&elements, "window-title").text.as_deref(), Some(expected.as_str()));
    });
}

#[test]
fn full_screen_and_presentation_hide_the_titlebar() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    scene_reader(&mut state);
    let mut runtime = runtime_for(state);
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(has_key(&runtime.elements(), "window-titlebar"));

    runtime.set_full_screen(true);
    // The shell's own pane motion settles the height change over a few frames.
    for _ in 0..40 {
        runtime.frame(1.0 / 60.0);
    }
    let full = runtime.elements();
    assert!(!has_key(&full, "window-titlebar"), "OS full screen hides the title row");
    assert!(!has_key(&full, "window-titlebar-spacer"), "OS full screen drops the spacer too");
    let full_shell = element(&full, "shell").rect;
    assert!(full_shell[1].abs() < 0.5, "full-screen content starts at the window top: {full_shell:?}");
    assert!((full_shell[3] - 760.0).abs() < 1.0, "full-screen content fills the window: {full_shell:?}");
    assert_eq!(element(&full, "kit-root").rect, [0.0, 0.0, 1100.0, 760.0]);

    runtime.set_full_screen(false);
    for _ in 0..40 {
        runtime.frame(1.0 / 60.0);
    }
    let restored = runtime.elements();
    assert!(has_key(&restored, "window-titlebar"), "leaving full screen brings it back");
    assert!(has_key(&restored, "window-titlebar-spacer"));
    assert!((element(&restored, "shell").rect[1] - TITLEBAR_HEIGHT).abs() < 0.5);

    let mut state = window(&temp);
    scene_presentation(&mut state);
    let elements = render(state);
    assert!(has_key(&elements, PRESENTATION_KEY), "the presentation modal is open");
    assert!(!has_key(&elements, "window-titlebar"), "presentation hides the title row behind the slides");
    assert!(!has_key(&elements, "window-titlebar-spacer"), "presentation drops the title spacer");
    assert!((element(&elements, "shell").rect[1]).abs() < 0.5, "presentation content starts at the window top");
}

#[test]
fn the_linux_window_frame_rounds_and_borders_only_while_floating() {
    let temp = TempDir::new().unwrap();
    let mut state = window(&temp);
    scene_reader(&mut state);
    let elements = render(state);
    assert_eq!(element(&elements, "window-frame").rect, [0.0, 0.0, 1100.0, 760.0], "the frame wraps the window");
    assert_eq!(element(&elements, "window-surface").rect, [0.0, 0.0, 1100.0, 760.0]);

    let mut state = window(&temp);
    scene_reader(&mut state);
    let mut runtime = runtime_for(state);
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime.set_maximized(true);
    runtime.frame(1.0 / 60.0);
    let maximized = runtime.elements();
    assert!(has_key(&maximized, "window-frame"));
    assert!(has_key(&maximized, "window-surface"));

    runtime.set_maximized(false);
    runtime.set_full_screen(true);
    for _ in 0..40 {
        runtime.frame(1.0 / 60.0);
    }
    let full = runtime.elements();
    assert!(has_key(&full, "window-surface"));
}

#[test]
fn maximize_swaps_the_restore_glyph_and_label() {
    lmdv_i18n::with_locale("en", || {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_reader(&mut state);
        let mut runtime = runtime_for(state);
        runtime.frame(0.0);
        runtime.frame(0.0);
        let elements = runtime.elements();
        assert!(has_key(&elements, "window-caption-symbol-maximize"));
        assert!(!has_key(&elements, "window-caption-symbol-restore"));
        assert_eq!(
            element(&elements, "window-caption-maximize").label.as_deref(),
            Some(lmdv_i18n::t!("window.maximize"))
        );

        runtime.set_maximized(true);
        runtime.frame(1.0 / 60.0);
        let elements = runtime.elements();
        assert!(has_key(&elements, "window-caption-symbol-restore"), "maximized shows the restore glyph");
        assert!(!has_key(&elements, "window-caption-symbol-maximize"));
        assert_eq!(
            element(&elements, "window-caption-maximize").label.as_deref(),
            Some(lmdv_i18n::t!("window.restore"))
        );

        runtime.set_maximized(false);
        runtime.frame(2.0 / 60.0);
        let elements = runtime.elements();
        assert!(has_key(&elements, "window-caption-symbol-maximize"));
        assert!(!has_key(&elements, "window-caption-symbol-restore"));
    });
}

#[test]
fn the_linux_caption_buttons_are_wired_and_follow_window_actions() {
    lmdv_i18n::with_locale("en", || {
        let temp = TempDir::new().unwrap();
        let state = window(&temp);
        let mut runtime = runtime_for(state);
        runtime.frame(0.0);
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();
        for key in ["window-caption-minimize", "window-caption-maximize", "window-caption-close"] {
            let node = a11y(&tree, key).unwrap_or_else(|| panic!("no a11y node {key}"));
            assert_eq!(node["role"], "button", "{key}");
            assert!(a11y_actions(node).contains(&"click"), "{key} carries a press handler while enabled: {node}");
        }

        // Both actions are wired; headless minimize/maximize may no-op, and
        // neither press starts a window drag.
        click(&mut runtime, "window-caption-minimize");
        assert_eq!(runtime.take_titlebar_action(), None, "minimize is not a drag");
        click(&mut runtime, "window-caption-maximize");
        assert_eq!(runtime.take_titlebar_action(), None, "maximize is not a drag");
        assert!(!runtime.state.ui.close_requested);

        // A disallowed action dims its button and removes the click action.
        runtime.set_window_manager_state(
            WindowManagerState::default()
                .with_actions(WindowActions::default().with_minimize(Some(false)).with_close(Some(false))),
        );
        runtime.frame(0.0);
        runtime.frame(0.0);
        let elements = runtime.elements();
        assert!(element(&elements, "window-caption-minimize").disabled, "minimize is disabled");
        assert!(!element(&elements, "window-caption-maximize").disabled, "None means enabled");
        assert!(element(&elements, "window-caption-close").disabled, "close is disabled");
        let tree = runtime.accessibility_json();
        let minimize = a11y(&tree, "window-caption-minimize").expect("minimize node");
        assert!(!a11y_actions(minimize).contains(&"click"), "a disabled button has no click action");
        let maximize = a11y(&tree, "window-caption-maximize").expect("maximize node");
        assert!(a11y_actions(maximize).contains(&"click"), "maximize stays wired");
    });
}

#[test]
fn a_close_press_routes_through_the_dirty_guard() {
    let temp = TempDir::new().unwrap();
    let state = window(&temp);
    let mut runtime = runtime_for(state);
    runtime.frame(0.0);
    runtime.frame(0.0);
    click(&mut runtime, "window-caption-close");
    assert!(runtime.state.ui.close_requested, "a clean window asks to close");
    assert!(runtime.state.prompt().is_none());

    let dirty_temp = TempDir::new().unwrap();
    let mut state = window(&dirty_temp);
    let tab = state.open_synthetic("Draft", "text");
    let doc = state.tab(tab).and_then(crate::window::Tab::document).cloned().expect("the document");
    doc.apply(0..4, "changed");
    state.sync_tab_dirty(&doc);
    let mut runtime = runtime_for(state);
    runtime.frame(0.0);
    runtime.frame(0.0);
    click(&mut runtime, "window-caption-close");
    assert!(!runtime.state.ui.close_requested, "the dirty guard holds the close");
    assert!(
        matches!(runtime.state.prompt(), Some(crate::editor::Prompt::CloseWindow)),
        "the save question opens through the same guard"
    );
}

#[test]
fn the_titlebar_buttons_stay_live_while_a_modal_is_open() {
    let temp = TempDir::new().unwrap();
    let state = window(&temp);
    let mut runtime = runtime_for(state);
    runtime.frame(0.0);
    runtime.update(|state: &mut WindowState, tx| state.open_settings(tx));
    runtime.frame(0.0);
    runtime.frame(0.0);
    assert!(runtime.state.settings_is_open(), "the settings modal is open");
    assert!(has_key(&runtime.elements(), "window-titlebar"), "the title row stays outside the modal scrim");
    click(&mut runtime, "window-caption-close");
    assert!(runtime.state.ui.close_requested, "the window control works above the modal");
}

#[test]
fn only_the_titlebar_drags_the_window() {
    lmdv_i18n::with_locale("en", || {
        use rune::TitlebarAction;
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_reader(&mut state);
        state.left.set_open(true);
        state.right.set_open(true);
        let mut runtime = runtime_for(state);
        for _ in 0..90 {
            runtime.frame(1.0 / 60.0);
        }
        let elements = runtime.elements();
        let rect = |key: &str| element(&elements, key).rect;
        let browser = rect("browser-pane");
        assert!(
            browser[1].abs() <= TITLEBAR_HEIGHT + 0.5,
            "the sidebar content starts under the titlebar: {browser:?}"
        );
        assert!((browser[1] + browser[3] - 760.0).abs() < 1.5, "the sidebar content reaches the bottom: {browser:?}");
        let toolbar = rect("toolbar");
        let rail = rect("toolbar-rail");
        let strip = rect("titlebar-strip");
        assert!(has_key(&elements, "toolbar-drag-shield-leading"));
        assert!(has_key(&elements, "toolbar-drag-shield-trailing"));
        assert!(has_key(&elements, "titlebar-strip-drag-shield"));

        // Linux defers a drag press until the pointer moves past its threshold;
        // move 12 pt after the press and read the emitted titlebar action.
        let press = |runtime: &mut Runtime<WindowState>, x: f32, y: f32| -> Option<TitlebarAction> {
            runtime.pointer_move(x, y);
            runtime.pointer_down(x, y);
            runtime.pointer_move(x + 12.0, y);
            runtime.frame(1.0 / 60.0);
            let action = runtime.take_titlebar_action();
            runtime.pointer_up(x + 12.0, y);
            runtime.frame(1.0 / 60.0);
            action
        };

        // The title row is the only drag region.
        assert_eq!(press(&mut runtime, 500.0, TITLEBAR_HEIGHT / 2.0), Some(TitlebarAction::Drag), "titlebar drags");
        // The toolbar's blank middle (covered by the leading shield).
        let blank = ((toolbar[0] + 40.0 + rail[0]) / 2.0, toolbar[1] + toolbar[3] / 2.0);
        assert!(blank.0 > toolbar[0] && blank.0 < rail[0]);
        assert_eq!(press(&mut runtime, blank.0, blank.1), None, "toolbar blank must not drag");
        // The gap between two toolbar controls lives in the no-drag rail.
        let save = rect("save-toolbar");
        let reading = rect("reading-settings-toolbar");
        let gap_x = (save[0] + save[2] + reading[0]) / 2.0;
        let gap_y = save[1] + save[3] / 2.0;
        assert_eq!(press(&mut runtime, gap_x, gap_y), None, "a toolbar gap must not drag");
        // The strip above the main pane and the sidebar's top band must not drag.
        assert_eq!(press(&mut runtime, strip[0] + strip[2] / 2.0, strip[1] + strip[3] / 2.0), None, "strip");
        assert_eq!(press(&mut runtime, 150.0, TITLEBAR_HEIGHT + 8.0), None, "sidebar band");
        // A single tab's slot no longer drags the window either.
        let tab = elements
            .iter()
            .find(|element| element.path.contains("/t-tab-") && element.path.ends_with("/pill"))
            .or_else(|| {
                elements.iter().find(|element| element.key.as_deref().is_some_and(|k| k.starts_with("t-tab-")))
            });
        if let Some(tab) = tab {
            let (x, y) = (tab.rect[0] + tab.rect[2] / 2.0, tab.rect[1] + tab.rect[3] / 2.0);
            assert_eq!(press(&mut runtime, x, y), None, "a tab slot must not drag");
        }
    });
}
