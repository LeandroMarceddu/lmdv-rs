//! Tests for lmdv's 32 pt client-side titlebar.

use lmdv_core::ThemePref;
use rune::{Color, ElementInfo, Env, Key, KeyEvent, Mods, Runtime, WindowActions, WindowManagerState};
use tempfile::TempDir;

use crate::test_support;
use crate::titlebar::{
    TITLEBAR_HEIGHT, TitleAlignment, TitleSource, TitlebarPlatform, WINDOW_CORNER_RADIUS, WindowFramePlan,
    caption_enabled, caption_ink_override, compositing_available, current_platform, frame_environment,
    linux_frame_forced, maximize_glyph, session_is_x11, title_text, titlebar_plan, window_frame_plan, window_radius,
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

fn a11y<'a>(node: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if node.get("key").and_then(|value| value.as_str()) == Some(key) {
        return Some(node);
    }
    node.get("children")?.as_array()?.iter().find_map(|child| a11y(child, key))
}

fn a11y_actions(node: &rune::rune_json::Value) -> Vec<&str> {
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
fn caption_ink_override_uses_the_palette_ink_only_on_windows() {
    use crate::appearance::palette;
    let sepia = palette(ThemePref::Sepia, false);
    let black = palette(ThemePref::Black, true);
    assert_eq!(sepia.c.text_base.hex(), "#3b2f22ff", "sepia uses warm dark ink");
    assert_eq!(black.c.text_base.hex(), "#e6e6e3ff", "black uses warm light ink");
    assert_ne!(sepia.c.text_base, Color::BLACK, "sepia ink differs from Rune's light-scheme default");
    assert_ne!(black.c.text_base, Color::WHITE, "black ink differs from Rune's dark-scheme default");
    for (label, kit) in [
        ("light", palette(ThemePref::Light, false)),
        ("dark", palette(ThemePref::Dark, false)),
        ("system-light", palette(ThemePref::System, false)),
        ("system-dark", palette(ThemePref::System, true)),
        ("sepia", sepia),
        ("black", black),
    ] {
        assert_eq!(
            caption_ink_override(TitlebarPlatform::Windows, kit.c.text_base),
            Some(kit.c.text_base),
            "Windows Rune caption glyphs follow the {label} palette ink"
        );
        assert_eq!(
            caption_ink_override(TitlebarPlatform::Linux, kit.c.text_base),
            None,
            "Linux draws its own caption glyphs with the palette ink"
        );
        assert_eq!(
            caption_ink_override(TitlebarPlatform::MacOs, kit.c.text_base),
            None,
            "macOS keeps its native traffic lights"
        );
    }
}

#[test]
fn x11_session_classification_matches_the_environment() {
    assert!(session_is_x11(Some("x11"), None, Some(":0")), "XDG_SESSION_TYPE=x11 is X11");
    assert!(session_is_x11(Some("x11"), Some("wayland-0"), None), "explicit x11 wins");
    assert!(session_is_x11(None, None, Some(":0")), "DISPLAY without Wayland is X11");
    assert!(session_is_x11(None, Some(""), Some(":0")), "empty WAYLAND_DISPLAY counts as absent");
    assert!(!session_is_x11(Some("wayland"), Some("wayland-0"), Some(":0")), "Wayland session is not X11");
    assert!(!session_is_x11(None, Some("wayland-0"), Some(":0")), "WAYLAND_DISPLAY keeps Wayland");
    assert!(!session_is_x11(None, None, None), "headless/CI is not X11");
    assert!(!session_is_x11(None, None, Some("")), "empty DISPLAY is not X11");
    assert!(!session_is_x11(None, Some("wayland-0"), None), "Wayland without Xwayland stays rounded");
}

#[test]
fn bare_x11_falls_back_to_square_corners() {
    // Wayland and headless sessions never probe X11 and keep the 10 pt radius.
    assert!(
        compositing_available(false, || panic!("Wayland/headless must not open an X connection")),
        "off X11 corners stay rounded without a probe"
    );
    assert_eq!(window_radius(true, false, false), WINDOW_CORNER_RADIUS, "Wayland/headless stays at 10 pt");
    assert_eq!(window_radius(true, false, true), WINDOW_CORNER_RADIUS);

    // X11 keeps rounded corners only while a compositing manager owns the selection.
    assert!(compositing_available(true, || Some(1)), "a selection owner means compositing");
    assert!(compositing_available(true, || Some(0x1234)));
    assert!(!compositing_available(true, || Some(0)), "no selection owner is bare X11");
    assert!(!compositing_available(true, || None), "a connection/query failure falls back to bare X11");
    assert_eq!(window_radius(true, true, true), WINDOW_CORNER_RADIUS, "composited X11 stays rounded");
    assert_eq!(window_radius(true, true, false), 0.0, "bare X11 is square");

    // Maximized and full-screen windows are always square.
    for (x11, compositing) in [(false, false), (false, true), (true, false), (true, true)] {
        assert_eq!(window_radius(false, x11, compositing), 0.0, "non-floating windows are square");
    }
}

#[test]
fn window_frame_plan_wraps_only_linux_and_keeps_its_square_fallback() {
    let windows = window_frame_plan(TitlebarPlatform::Windows, true, true, true);
    assert_eq!(
        windows,
        WindowFramePlan { wrapped: false, radius: 0.0, border: false },
        "Windows keeps its native frame shape"
    );
    let macos = window_frame_plan(TitlebarPlatform::MacOs, true, false, false);
    assert_eq!(
        macos,
        WindowFramePlan { wrapped: false, radius: 0.0, border: false },
        "macOS keeps its native frame shape"
    );

    let rounded = window_frame_plan(TitlebarPlatform::Linux, true, true, true);
    assert_eq!(
        rounded,
        WindowFramePlan { wrapped: true, radius: WINDOW_CORNER_RADIUS, border: true },
        "composited floating X11 keeps rounded corners and the hairline border"
    );
    let wayland = window_frame_plan(TitlebarPlatform::Linux, true, false, false);
    assert_eq!(wayland.radius, WINDOW_CORNER_RADIUS, "Wayland/headless floating frame stays rounded");
    let bare = window_frame_plan(TitlebarPlatform::Linux, true, true, false);
    assert_eq!(
        bare,
        WindowFramePlan { wrapped: true, radius: 0.0, border: true },
        "bare X11 is square but keeps the floating hairline border"
    );
    let maximized = window_frame_plan(TitlebarPlatform::Linux, false, false, true);
    assert_eq!(
        maximized,
        WindowFramePlan { wrapped: true, radius: 0.0, border: false },
        "maximized/full-screen has no radius or border"
    );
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
        assert!(has_key(&elements, "window-captions"), "the app owns its caption cluster key");
        assert!(!has_key(&elements, "rune-frame"), "the old Rune caption wrapper key is gone");
        assert!(!has_key(&elements, "rune-caption"), "the old Rune caption key is gone");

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
    let surface = element(&elements, "window-surface");
    assert_eq!(surface.rect, [0.0, 0.0, 1100.0, 760.0]);
    let env = frame_environment();
    assert_eq!(
        surface.radius,
        window_radius(true, env.x11_session, env.compositing),
        "floating surface uses the session's effective radius"
    );
    if !env.x11_session || env.compositing {
        assert_eq!(surface.radius, WINDOW_CORNER_RADIUS, "Wayland/headless or composited X11 keeps 10 pt corners");
        assert!(surface.clips, "rounded surface clips descendants to its radius");
    } else {
        assert_eq!(surface.radius, 0.0, "bare X11 falls back to square corners");
        assert!(!surface.clips, "square surface adds no rounded clip");
    }
    assert!(surface.border_color.is_some(), "floating surface keeps its hairline border");

    let mut state = window(&temp);
    scene_reader(&mut state);
    let mut runtime = runtime_for(state);
    runtime.frame(0.0);
    runtime.frame(0.0);
    runtime.set_maximized(true);
    // Let any surface radius animation settle before asserting the square surface.
    for _ in 0..40 {
        runtime.frame(1.0 / 60.0);
    }
    let maximized = runtime.elements();
    assert!(has_key(&maximized, "window-frame"));
    assert!(has_key(&maximized, "window-surface"));
    let maximized_surface = element(&maximized, "window-surface");
    assert_eq!(maximized_surface.radius, 0.0, "maximized surface is square");
    assert!(!maximized_surface.clips, "maximized surface has no rounded clip");
    assert_eq!(maximized_surface.border_color, None, "maximized surface has no border");

    runtime.set_maximized(false);
    runtime.set_full_screen(true);
    for _ in 0..40 {
        runtime.frame(1.0 / 60.0);
    }
    let full = runtime.elements();
    assert!(has_key(&full, "window-surface"));
    let full_surface = element(&full, "window-surface");
    assert_eq!(full_surface.radius, 0.0, "full-screen surface is square");
    assert!(!full_surface.clips, "full-screen surface has no rounded clip");
    assert_eq!(full_surface.border_color, None, "full-screen surface has no border");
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
    assert!(has_key(&runtime.elements(), "window-titlebar"), "the title row stays above the modal scrim");

    // Rune's modal exemption keeps the chrome live while still trapping Tab in
    // the modal; the titlebar controls never become Tab stops.
    for _ in 0..24 {
        runtime.key(KeyEvent { key: Key::Tab, mods: Mods::default() });
        runtime.frame(1.0 / 60.0);
        let focused = runtime.elements().into_iter().find(|element| element.focused).and_then(|element| element.key);
        assert!(
            focused.as_deref().is_some_and(|key| key == crate::settings::SETTINGS_KEY || key.starts_with("settings-")),
            "Tab stays trapped in the settings modal: {focused:?}"
        );
    }

    // Dragging the title row still moves the window while the modal is open.
    let (bar_x, bar_y) = runtime.find("window-titlebar").expect("the title row");
    runtime.pointer_move(bar_x, bar_y);
    runtime.pointer_down(bar_x, bar_y);
    runtime.pointer_move(bar_x + 12.0, bar_y);
    runtime.frame(1.0 / 60.0);
    let drag = runtime.take_titlebar_action();
    runtime.pointer_up(bar_x + 12.0, bar_y);
    runtime.frame(1.0 / 60.0);
    assert_eq!(drag, Some(rune::TitlebarAction::Drag), "the title row drags above the modal");
    assert!(runtime.state.settings_is_open(), "dragging the title row does not dismiss the modal");

    // The caption buttons stay live, do not drag and do not dismiss the modal.
    click(&mut runtime, "window-caption-minimize");
    assert_eq!(runtime.take_titlebar_action(), None, "a caption button is no_window_drag");
    assert!(runtime.state.settings_is_open(), "a caption press does not dismiss the modal");
    click(&mut runtime, "window-caption-close");
    assert!(runtime.state.ui.close_requested, "the window control works above the modal");
    assert!(runtime.state.settings_is_open(), "closing the window does not dismiss the modal");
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
        let shell = rect("shell");
        let browser = rect("browser-pane");
        assert!((shell[1] - TITLEBAR_HEIGHT).abs() < 0.5, "the shell starts below the title row: {shell:?}");
        assert!(
            (browser[1] - TITLEBAR_HEIGHT).abs() <= 0.5,
            "the sidebar content starts under the titlebar with no sidebar-titlebar band: {browser:?}"
        );
        assert!((browser[1] + browser[3] - 760.0).abs() < 1.5, "the sidebar content reaches the bottom: {browser:?}");
        let toolbar = rect("toolbar");
        let main = rect("main-pane");
        assert!(
            toolbar[1] >= TITLEBAR_HEIGHT - 0.5 && toolbar[1] - TITLEBAR_HEIGHT <= 8.5,
            "the toolbar starts below the title row without an empty band: {toolbar:?}"
        );
        assert!(
            main[1] >= TITLEBAR_HEIGHT - 0.5 && main[1] - TITLEBAR_HEIGHT <= 8.5,
            "the main pane starts below the title row without an empty band: {main:?}"
        );
        let rail = rect("toolbar-rail");
        let strip = rect("titlebar-strip");
        assert!(has_key(&elements, "window-titlebar"));
        assert!(has_key(&elements, "window-captions"));
        assert!(has_key(&elements, "titlebar-strip"));
        assert!(!has_key(&elements, "sidebar-titlebar"), "SplitView::titlebar(false) omits the sidebar band");
        assert!(!has_key(&elements, "sidebar-titlebar-clear"));
        assert!(!has_key(&elements, "rune-frame"));
        assert!(!has_key(&elements, "rune-caption"));
        assert!(!has_key(&elements, "toolbar-drag-shield-leading"));
        assert!(!has_key(&elements, "toolbar-drag-shield-trailing"));
        assert!(!has_key(&elements, "titlebar-strip-drag-shield"));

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

        // The title row is the only drag region; caption buttons are no_window_drag.
        assert_eq!(press(&mut runtime, 500.0, TITLEBAR_HEIGHT / 2.0), Some(TitlebarAction::Drag), "titlebar drags");
        let minimize = rect("window-caption-minimize");
        assert_eq!(
            press(&mut runtime, minimize[0] + minimize[2] / 2.0, minimize[1] + minimize[3] / 2.0),
            None,
            "a caption button must not drag"
        );
        // The toolbar's blank middle is not a drag region.
        let blank = ((toolbar[0] + 40.0 + rail[0]) / 2.0, toolbar[1] + toolbar[3] / 2.0);
        assert!(blank.0 > toolbar[0] && blank.0 < rail[0]);
        assert_eq!(press(&mut runtime, blank.0, blank.1), None, "toolbar blank must not drag");
        // The gap between two toolbar controls does not drag either.
        let save = rect("save-toolbar");
        let reading = rect("reading-settings-toolbar");
        let gap_x = (save[0] + save[2] + reading[0]) / 2.0;
        let gap_y = save[1] + save[3] / 2.0;
        assert_eq!(press(&mut runtime, gap_x, gap_y), None, "a toolbar gap must not drag");
        // The strip above the main pane and the sidebar's top band do not drag.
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
