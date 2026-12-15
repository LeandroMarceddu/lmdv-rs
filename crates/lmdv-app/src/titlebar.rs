//! lmdv's own 32 pt slim client-side titlebar.
//!
//! Windows keeps Rune's 46 pt caption buttons over the trailing edge; macOS keeps
//! its native traffic lights at the leading edge and centres the document title;
//! Linux asks Rune for its own frame without caption controls and draws the flat
//! Windows-style caption buttons here. The row is hidden in OS full screen, in
//! presentation mode, and when `RUNE_LINUX_FRAME=0` keeps the native Linux frame.

use rune::{Align, Color, Cx, El, Icon, TextStyle, Tx, el, icon, row, text};
use rune_kit::Kit;

use crate::icons;
use crate::window::{Tab, WindowState};

/// Height of the app's title row in points.
pub(crate) const TITLEBAR_HEIGHT: f32 = 32.0;
/// Width of a Linux app-drawn caption button (Windows' and Electron's 46).
const CAPTION_BUTTON_WIDTH: f32 = 46.0;
/// Size of the caption symbols in points.
const CAPTION_SYMBOL: f32 = 10.0;
/// Size of the app mark in the title row.
const APP_MARK: f32 = 16.0;
/// Padding of the leading title content.
const TITLE_PAD: f32 = 12.0;
/// Gap between the app mark and the title, and before the trailing controls.
const TITLE_GAP: f32 = 8.0;
/// Hover wash of the caption ink (Windows 11's ~10%).
const HOVER_WASH: f32 = 0.10;
/// Press wash of the caption ink (Windows 11's ~20%).
const PRESS_WASH: f32 = 0.20;
/// Disabled caption symbol alpha (Windows 11's disabled text).
const DISABLED_ALPHA: f32 = 0x5C as f32 / 255.0;
/// Windows 11's red close hover fill.
const CLOSE_FILL: Color = Color { r: 0.8075, g: 0.0058, b: 0.0169, a: 1.0 };
/// The title face: 12 pt semibold.
const TITLE_FONT: TextStyle = TextStyle::new(12.0, 600.0);

/// Which platform's titlebar layout the app draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TitlebarPlatform {
    Windows,
    Linux,
    MacOs,
}

/// The platform this build targets.
pub(crate) fn current_platform() -> TitlebarPlatform {
    if cfg!(target_os = "macos") {
        TitlebarPlatform::MacOs
    } else if cfg!(target_os = "windows") {
        TitlebarPlatform::Windows
    } else {
        TitlebarPlatform::Linux
    }
}

/// Where the title text comes from for a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TitleSource {
    /// The localized window title (`state.window_title()`), quotes and dirty dot included.
    WindowTitle,
    /// The active tab's full title, or `lmdv` on a start page.
    ActiveTabTitle,
}

/// How the title sits in the row for a target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TitleAlignment {
    /// App mark and title at the leading edge.
    Leading,
    /// Centred between equal leading and trailing spacers.
    Centered,
}

/// The pure layout plan for one target's titlebar row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TitlebarPlan {
    pub title_source: TitleSource,
    pub title_alignment: TitleAlignment,
    /// Show the 16 pt app mark before the title.
    pub app_mark: bool,
    /// Draw the flat Windows-style caption buttons in the app (Linux).
    pub app_captions: bool,
    /// Leading spacer clearing the macOS traffic lights.
    pub leading_inset: f32,
    /// Trailing spacer clearing Rune's Windows caption cluster.
    pub trailing_inset: f32,
}

/// Plans the row for `platform`: Windows has the mark and title left with a
/// trailing inset for Rune's captions; Linux has the mark and title left with
/// app-drawn captions; macOS has no mark, no inset from Rune's caption cluster
/// and centres the active tab's title between matching traffic-light spacers.
pub(crate) fn titlebar_plan(platform: TitlebarPlatform, chrome_trailing: f32, titlebar_inset: f32) -> TitlebarPlan {
    let chrome_trailing = if chrome_trailing.is_finite() { chrome_trailing.max(0.0) } else { 0.0 };
    let titlebar_inset = if titlebar_inset.is_finite() { titlebar_inset.max(0.0) } else { 0.0 };
    match platform {
        TitlebarPlatform::Windows => TitlebarPlan {
            title_source: TitleSource::WindowTitle,
            title_alignment: TitleAlignment::Leading,
            app_mark: true,
            app_captions: false,
            leading_inset: 0.0,
            trailing_inset: chrome_trailing,
        },
        TitlebarPlatform::Linux => TitlebarPlan {
            title_source: TitleSource::WindowTitle,
            title_alignment: TitleAlignment::Leading,
            app_mark: true,
            app_captions: true,
            leading_inset: 0.0,
            trailing_inset: 0.0,
        },
        TitlebarPlatform::MacOs => TitlebarPlan {
            title_source: TitleSource::ActiveTabTitle,
            title_alignment: TitleAlignment::Centered,
            app_mark: false,
            app_captions: false,
            leading_inset: titlebar_inset,
            trailing_inset: titlebar_inset,
        },
    }
}

/// Picks the title text for `source`.
pub(crate) fn title_text(source: TitleSource, window_title: &str, active_tab_title: Option<&str>) -> String {
    match source {
        TitleSource::WindowTitle => window_title.to_owned(),
        TitleSource::ActiveTabTitle => active_tab_title.filter(|title| !title.is_empty()).unwrap_or("lmdv").to_owned(),
    }
}

/// A window action is enabled unless the window manager explicitly disallows it.
pub(crate) fn caption_enabled(action: Option<bool>) -> bool {
    action != Some(false)
}

/// The maximize button's glyph: restore down while maximized.
pub(crate) fn maximize_glyph(maximized: bool) -> &'static Icon {
    if maximized { &icons::WINDOW_RESTORE } else { &icons::WINDOW_MAXIMIZE }
}

/// Whether `RUNE_LINUX_FRAME` keeps the native Linux frame (`0`).
pub(crate) fn linux_frame_forced(value: Option<&str>) -> bool {
    value == Some("0")
}

static LINUX_NATIVE_FRAME: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Whether `RUNE_LINUX_FRAME=0` keeps the native Linux frame for this process.
pub(crate) fn linux_native_frame_forced() -> bool {
    *LINUX_NATIVE_FRAME.get_or_init(|| {
        cfg!(target_os = "linux") && linux_frame_forced(std::env::var("RUNE_LINUX_FRAME").ok().as_deref())
    })
}

/// Radius, in points, of lmdv's Linux rounded window frame (Rune's CSD radius).
pub(crate) const WINDOW_CORNER_RADIUS: f32 = 10.0;
/// Hairline border drawn inside the Linux window edge while floating.
const WINDOW_BORDER: f32 = 0.5;

/// Wraps the app's view in lmdv's Linux rounded window surface. The outer
/// element has no fill so a transparent window clears the corners outside the
/// radius to the desktop; the inner surface fills the window, clips every child
/// (titlebar and overlays included) to the radius, and draws a slightly darker
/// hairline border while floating. Maximized and full-screen windows fill the
/// window square with no border. Other platforms keep their native frame, and
/// `RUNE_LINUX_FRAME=0` keeps the native Linux frame with no wrapper.
pub(crate) fn window_frame(inner: El, cx: &Cx<WindowState>, kit: &Kit) -> El {
    #[cfg(target_os = "linux")]
    {
        if linux_native_frame_forced() {
            return inner;
        }
        let floating = !cx.is_full_screen() && !cx.is_maximized();
        let radius = if floating { WINDOW_CORNER_RADIUS } else { 0.0 };
        let mut surface =
            el().key("window-surface").w_full().h_full().fill(kit.c.bg_deep).radius(radius).clip_rounded(radius);
        if floating {
            // The surface's own border paints inside the edge and clips
            // descendants inside the border's padding box, so it stays visible
            // above the shell without adding a hit-testable overlay child.
            surface = surface.border(WINDOW_BORDER, kit.c.border_strong);
        }
        surface = surface.child(inner);
        el().key("window-frame").w_full().h_full().child(surface)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (cx, kit);
        inner
    }
}

/// The app's titlebar row, or `None` in OS full screen, in presentation mode,
/// and when Linux native frames are forced.
pub(crate) fn window_titlebar(state: &WindowState, cx: &Cx<WindowState>, kit: &Kit) -> Option<El> {
    if cx.is_full_screen() || state.presentation_open() || linux_native_frame_forced() {
        return None;
    }
    let platform = current_platform();
    let plan = titlebar_plan(platform, cx.chrome_insets().trailing, cx.titlebar_inset());
    let window_title = state.window_title();
    let active_title = state.active_tab().filter(|tab| !tab.is_start()).map(Tab::full_title);
    let title = title_text(plan.title_source, &window_title, active_title.as_deref());

    let mut bar = row()
        .key("window-titlebar")
        // The view adds this row as the last kit-root layer element; positioning
        // it at the window's top-left keeps it over full-window modal scrims.
        .absolute(0.0, 0.0)
        .w_full()
        .h(TITLEBAR_HEIGHT)
        .window_drag()
        .fill(kit.c.bg_deep)
        .border_sides([0.0, 0.0, 1.0, 0.0], kit.c.border_muted)
        .items_center();

    match plan.title_alignment {
        TitleAlignment::Centered => {
            bar = bar
                .child(inset_spacer("window-titlebar-leading-inset", plan.leading_inset))
                .child(title_el(&title, kit, plan.title_alignment))
                .child(inset_spacer("window-titlebar-trailing-inset", plan.trailing_inset));
        }
        TitleAlignment::Leading => {
            bar = bar.child(title_left(&title, kit, plan.app_mark));
            if plan.app_captions {
                let actions = cx.window_actions();
                let maximized = cx.is_maximized();
                bar = bar.child(app_captions(
                    caption_enabled(actions.minimize),
                    caption_enabled(actions.maximize),
                    caption_enabled(actions.close),
                    maximized,
                    kit,
                ));
            } else {
                bar = bar.child(inset_spacer("window-titlebar-trailing-spacer", plan.trailing_inset));
            }
        }
    }
    Some(bar)
}

fn inset_spacer(key: &'static str, width: f32) -> El {
    el().key(key).w(width).h(1.0).a11y_hidden()
}

fn title_el(title: &str, kit: &Kit, alignment: TitleAlignment) -> El {
    let el = text(title.to_owned())
        .key("window-title")
        .label(title.to_owned())
        .font(TITLE_FONT)
        .color(kit.c.text_base)
        .truncate()
        .min_w(0.0);
    match alignment {
        TitleAlignment::Leading => el.grow(1.0),
        TitleAlignment::Centered => el.grow(1.0).align(Align::Center),
    }
}

fn title_left(title: &str, kit: &Kit, app_mark: bool) -> El {
    let mut content = row()
        .key("window-titlebar-leading")
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .pl(TITLE_PAD)
        .pr(TITLE_GAP)
        .gap(TITLE_GAP)
        .items_center();
    if app_mark {
        // The real app icon in its own colours (ink tile, warm page, ochre
        // ribbon), not the monochrome generic page glyph.
        content = content.child(icon(&icons::APP_TILE, APP_MARK).key("window-app-mark").a11y_hidden());
    }
    content.child(title_el(title, kit, TitleAlignment::Leading))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptionAction {
    Minimize,
    Maximize,
    Close,
}

/// The Linux caption cluster. The group carries Rune's own caption keys
/// (`rune-caption` under a `rune-frame` wrapper) so Rune's whole-window modal
/// isolation keeps the window buttons live while a modal is open.
fn app_captions(minimize: bool, maximize: bool, close: bool, maximized: bool, kit: &Kit) -> El {
    row().key("rune-frame").h_full().items_center().no_window_drag().child(
        row()
            .key("rune-caption")
            .h_full()
            .items_center()
            .child(caption_button(CaptionAction::Minimize, minimize, maximized, kit))
            .child(caption_button(CaptionAction::Maximize, maximize, maximized, kit))
            .child(caption_button(CaptionAction::Close, close, maximized, kit)),
    )
}

fn caption_button(action: CaptionAction, enabled: bool, maximized: bool, kit: &Kit) -> El {
    let c = &kit.c;
    let ink = c.text_base;
    let label = match action {
        CaptionAction::Minimize => lmdv_i18n::t!("window.minimize"),
        CaptionAction::Maximize if maximized => lmdv_i18n::t!("window.restore"),
        CaptionAction::Maximize => lmdv_i18n::t!("window.maximize"),
        CaptionAction::Close => lmdv_i18n::t!("window.close"),
    };
    let key = match action {
        CaptionAction::Minimize => "window-caption-minimize",
        CaptionAction::Maximize => "window-caption-maximize",
        CaptionAction::Close => "window-caption-close",
    };
    let glyph_key = match action {
        CaptionAction::Minimize => "window-caption-symbol-minimize",
        CaptionAction::Maximize if maximized => "window-caption-symbol-restore",
        CaptionAction::Maximize => "window-caption-symbol-maximize",
        CaptionAction::Close => "window-caption-symbol-close",
    };
    let glyph = match action {
        CaptionAction::Minimize => &icons::MINUS,
        CaptionAction::Maximize => maximize_glyph(maximized),
        CaptionAction::Close => &icons::WINDOW_CLOSE,
    };
    let symbol_ink = if enabled { ink } else { ink.alpha(DISABLED_ALPHA) };
    let glyph_el = icon(glyph, CAPTION_SYMBOL).key(glyph_key).color(symbol_ink).a11y_hidden();
    let mut button = el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(false)
        .disabled(!enabled)
        .size(CAPTION_BUTTON_WIDTH, TITLEBAR_HEIGHT)
        // Center the 10 pt symbol in its 46 x 32 hit target; an uncentered `el()`
        // pins children to the top-left.
        .center()
        .no_window_drag()
        .fill(Color::TRANSPARENT);
    if enabled {
        button = button.hover_group();
        if action == CaptionAction::Close {
            button = button.hover_fill(CLOSE_FILL).press_fill(CLOSE_FILL).child(glyph_el.group_color(Color::WHITE));
        } else {
            button = button.hover_fill(ink.alpha(HOVER_WASH)).press_fill(ink.alpha(PRESS_WASH)).child(glyph_el);
        }
        button = match action {
            CaptionAction::Minimize => button.on_press(|_: &mut WindowState, tx: &mut Tx| tx.minimize()),
            CaptionAction::Maximize => button.on_press(|_: &mut WindowState, tx: &mut Tx| tx.toggle_maximized()),
            CaptionAction::Close => button.on_press(|state: &mut WindowState, _: &mut Tx| state.request_close_window()),
        };
    } else {
        button = button.child(glyph_el);
    }
    button
}
