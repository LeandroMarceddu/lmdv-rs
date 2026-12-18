//! The window's view: toolbar band, tab strip, start page, the parsed reader,
//! the source-preview fallback and the Help/shortcuts dialog.
//!
//! Views are pure: they only read state and return elements. Every button's
//! handler dispatches a command or mutates [`WindowState`] for the next frame.

use lmdv_core::{DocStatus, Document, DocumentKey, ScrollAnchor, ThemePref, ToolbarButtonSize};
use lmdv_render::{DetailsState, RenderWires};
use rune::{
    Align, Color, Cursor, Cx, El, GrowthSpec, LiveRegion, Phase, PointerButton, PointerPress, ScrollSpec, TextStyle,
    Transition, Tx, col, el, icon, row, text, text_input,
};
use rune_kit::shell::{SidebarPeek, SplitView, TabItem, TabItemStatus, TabOrientation, TabStrip, Toolbar};
use rune_kit::syntax::SyntaxTheme;
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, IconButton, IconButtonVariant, Kit, Menu, MenuItem, Placement, State,
    popover,
};

use crate::commands::lookup_command;
use crate::edit_ui::{
    FindField, FormatMenu, FormatMenuRow, GotoLine, SOURCE_FIELD_KEY, SOURCE_SCROLL_KEY, SlashMenu, WikiMenu,
};
use crate::editor::{NARROW_SPLIT_WIDTH, SPLIT_DEFAULT};
use crate::images::WindowImages;
use crate::math::WindowMath;
use crate::minimap::{MinimapKind, MinimapMark};
use crate::reader_find::{READER_FIND_BAND, READER_FIND_QUERY_KEY};
use crate::reading_meta::{TAB_META_GAP, TAB_META_TRAILING};
use crate::window::{
    HelpView, Mode, Notice, NoticeKind, Tab, TabSource, WindowState, WorkspaceAction, parse_tab_key, tab_key,
};
use crate::{icons, outline, reader};

/// Source lines drawn before the preview stops. The real renderer virtualizes
/// in P2; a cap keeps the placeholder honest for large files.
pub const PREVIEW_MAX_LINES: usize = 300;
/// Source bytes shaped before the preview stops, so one enormous line cannot
/// freeze the first frame.
pub const PREVIEW_MAX_BYTES: usize = 256 * 1024;

/// The “Drop to open” card's element key (H-12).
pub const DROP_CARD_KEY: &str = "drop-card";
/// The drop card's centered layer (D-01).
pub const DROP_OVERLAY_KEY: &str = "drop-overlay";
/// Below this toolbar width the separators disappear (T-34).
pub const TOOLBAR_SEPARATORS_MIN: f32 = 720.0;
/// Below this width Open and Help disappear, leaving Ctrl+O and F1 (T-34).
pub const TOOLBAR_CORE_MIN: f32 = 640.0;
/// Below this width the strip's `+` disappears, leaving Ctrl+T and the tab
/// list (T-34).
pub const TAB_PLUS_MIN: f32 = 560.0;
/// The window's content shell, named by each tab's `aria-controls` (A-05).
pub const SHELL_KEY: &str = "shell";

/// OI-244: the rename dialog's field keys, shared by the dialog and command.
pub const RENAME_NAME_KEY: &str = "rename-name-input";
pub const RENAME_FOLDER_KEY: &str = "rename-folder-input";

/// OI-249: the bulk-replace dialog's field keys, shared by the dialog and command.
pub const BULK_FIND_KEY: &str = "bulk-find-input";
pub const BULK_REPLACE_KEY: &str = "bulk-replace-input";

/// OI-214: the full-window slide presentation's keys, used by headless trees
/// and by the command that focuses the modal.
pub const PRESENTATION_KEY: &str = "presentation";
pub const PRESENTATION_SLIDE_KEY: &str = "presentation-slide";
pub const PRESENTATION_SOURCE_KEY: &str = "presentation-source";
pub const PRESENTATION_CLOSE_KEY: &str = "presentation-close";
/// OI-243: the localized notice shown when a slide is cut by the byte cap.
pub const PRESENTATION_TRUNCATED_KEY: &str = "presentation-truncated";
/// OI-218/OI-243: a slide's drawn content is bounded by source bytes so a
/// pathological document cannot stall a frame. Slides are drawn from the
/// already-parsed document model (OI-235); the cap narrows the drawn block
/// range and truncates the boundary block's rendered content.
pub const PRESENTATION_MAX_BYTES: usize = 24_000;

/// OI-203: the structure minimap's strip, pinned over the article's own
/// scrollbar. It lives in the empty right margin, so text selection and links
/// keep their own clicks.
pub const MINIMAP_KEY: &str = "article-minimap";
pub const MINIMAP_TICK_PREFIX: &str = "article-minimap-tick-";
/// OI-221: the selection stats popup's layer key and its hidden anchor.
pub const SELECTION_STATS_KEY: &str = "selection-stats";
const SELECTION_STATS_ANCHOR: &str = "selection-stats-anchor";
const MINIMAP_WIDTH: f32 = 8.0;
const MINIMAP_TICK_W: f32 = 6.0;
const MINIMAP_TICK_H: f32 = 2.0;

/// The editor header's line count and block count are catalog plurals.
const EDITOR_LINES: lmdv_i18n::PluralKey = lmdv_i18n::plural_key("editor.lines");
/// The block count's plural base.
const EDITOR_BLOCKS: lmdv_i18n::PluralKey = lmdv_i18n::plural_key("editor.blocks");

/// A localized count with its CLDR plural form and grouped number.
fn counted(key: lmdv_i18n::PluralKey, n: usize) -> String {
    let count = lmdv_i18n::number(n as i64);
    lmdv_i18n::render(lmdv_i18n::plural(key, n as u64), &[("n", &count)])
}

/// The window view.
pub(crate) fn view(state: &WindowState, cx: &mut Cx<WindowState>) -> El {
    // The window chrome, the article and every overlay draw from the same
    // scheme palette (J-01/OI-019): light, system and dark use the kit's neutral
    // palettes, sepia and black their original tokens.
    let prefs = state.shared().prefs().clone();
    let kit = crate::appearance::palette_with_edit(prefs.theme, cx.system_dark(), prefs.theme_edit.as_ref());
    // Uncoloured text, icons and text fields take the scheme's ink, and their
    // keyboard focus rings its accent (the original's 2 px outline), so the
    // editor and every bar's fields stay readable in sepia and black too.
    cx.foreground(kit.c.text_base);
    cx.focus_ring(2.0, 1.5, kit.c.border_focus);
    // The panes draw at the side-panel text size; everything else keeps the
    // window's type scale.
    let pane_kit = crate::settings::pane_kit(&kit, state.shared().prefs().reader.side_size);
    let mut layer = Vec::new();
    // The table preview plans its column widths when it opens; this keeps the
    // last window body available to the command handler (V-18).
    if let Some(size) = cx.layout_size("window-body") {
        state.tables.viewport.set(size);
    }

    // The torn tab's ghost goes in first, under the menus and dialogs.
    let main = main_body(state, cx, &kit, &mut layer);
    let share = share_menu(state, &kit, &mut layer);
    // The panes read the previous frame's layout (the browser's keyboard menu
    // follows its row), so build them before the split mounts them.
    // SplitView reserves an empty `sidebar-titlebar` drag band above the sidebar
    // content (it is for apps whose toolbar is the titlebar). With the dedicated
    // titlebar above, fold that band away: shift the browser pane up over it and
    // grow it by the same amount so it still reaches the bottom. Its root is a
    // `no_window_drag` hit target, so the covered band cannot move the window.
    let sidebar_band = 8.0 + rune_kit::shell::toolbar_height(&kit);
    let sidebar = crate::browser::pane(state, cx, &pane_kit).no_window_drag().grow(1.0).mt(-sidebar_band);
    let inspector = outline::pane(state, cx, &pane_kit)
        .on_magnify(|state: &mut WindowState, event, _: &mut Tx| state.pane_magnify(event.delta));
    let shell = SplitView::new(main)
        .sidebar(&state.left, |state: &mut WindowState| &mut state.left, sidebar)
        .inspector(&state.right, |state: &mut WindowState| &mut state.right, inspector)
        .toolbar(toolbar(state, cx, share, &kit))
        // The app titlebar above clears the macOS traffic lights; the shell below
        // needs no inset of its own.
        .titlebar_inset(0.0)
        .frame_inset(8.0)
        .toolbar_in_panel()
        // F-20/OI-179: the current kit grips are real Tab stops with a visible
        // focus ring; plain arrows step 16 pt, Shift+arrows 64 pt. Their names
        // come from the six catalogs rather than the kit's English defaults.
        .grip_tab_stop(true)
        .grip_step(16.0, 64.0)
        .grip_labels(lmdv_i18n::t!("pane.resizeTree"), lmdv_i18n::t!("pane.resizeToc"))
        .hide_sidebar_toggle()
        // F-19: a folded pane peeks over the text instead of docking.
        .sidebar_peek(SidebarPeek::new())
        .reduced_motion(cx.is_reduced_motion())
        .build(&kit)
        // O-14: the mouse's side buttons navigate over the whole window, as
        // they do in a browser. Only elements that opt in hear a non-primary
        // button, so this handler never takes a plain click; `role("group")`
        // puts back the role a press handler would otherwise turn into
        // `button`.
        .pointer_buttons([PointerButton::Back, PointerButton::Forward])
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            // F-19: a click outside the peek closes it before it navigates.
            if state.left.is_peeking() {
                state.left.end_peek();
            }
            state.nav_pointer_button(tx.button(), tx);
        })
        // A-05: the shell is the panel the tablist's tabs control. The kit's
        // SplitView already keys its root `shell`; asserting the key here keeps
        // `El::controls` pointed at a real node rather than a dangling id.
        .key(SHELL_KEY)
        .role("group");

    // T-16's card floats under its tab, below every menu and dialog.
    crate::tab_card::card(state, &kit, &mut layer);
    // OI-209: the link-hover card, over the article but under every dialog.
    link_peek_popover(state, &kit, &mut layer);
    // OI-221: a small read-only card for the live selection, under every dialog.
    selection_stats_popover(state, cx, &kit, &mut layer);
    crate::browser::context_menu(state, &kit, &mut layer);
    crate::help::full_help_dialog(state, cx, &kit, &mut layer);
    help_dialog(state, cx, &kit, &mut layer);
    task_inbox_dialog(state, cx, &kit, &mut layer);
    template_picker_dialog(state, &kit, &mut layer);
    backlinks_dialog(state, cx, &kit, &mut layer);
    content_search_dialog(state, cx, &kit, &mut layer);
    workspaces_dialog(state, &kit, &mut layer);
    bookmark_dialog(state, &kit, &mut layer);
    rename_dialog(state, &kit, &mut layer);
    bulk_replace_dialog(state, &kit, &mut layer);
    crate::table_ui::tools_overlay(state, &kit, &mut layer);
    compare_dialog(state, cx, &kit, &mut layer);
    diagnostics_dialog(state, &kit, &mut layer);
    snapshot_history_dialog(state, &kit, &mut layer);
    annotation_dialog(state, &kit, &mut layer);
    editor_dialog(state, &kit, &mut layer);
    block_context_menu(state, &kit, &mut layer);
    link_context_menu(state, &kit, &mut layer);
    tab_context_menu(state, &kit, &mut layer);
    crate::table_ui::preview_overlay(state, cx, &kit, &mut layer);
    crate::table_ui::grid_overlay(state, cx, &kit, &mut layer);
    crate::lightbox::overlay(state, cx, &kit, &mut layer);
    presentation_overlay(state, cx, &kit, &mut layer);
    crate::palette_ui::overlay(state, cx, &kit, &mut layer);
    crate::settings_ui::overlay(state, cx, &kit, &mut layer);
    drop_overlay(state, &kit, &mut layer);
    // The app titlebar is top chrome, not the base descendant: the base is a
    // column that reserves its 32 pt with a leading spacer when it shows, while
    // `rune_kit::root` keeps its [0, 0] full-window origin so every overlay's
    // window-space coordinates stay unchanged. The titlebar itself is the last
    // layer element, above modal scrims, menus and popovers, so the window
    // buttons keep working while a modal is open. It is absent in full screen,
    // presentation and with the native Linux frame (no spacer then either).
    let titlebar = crate::titlebar::window_titlebar(state, cx, &kit);
    let mut content = col().key("window-content").w_full().h_full();
    if titlebar.is_some() {
        content = content
            .child(el().key("window-titlebar-spacer").w_full().h(crate::titlebar::TITLEBAR_HEIGHT).a11y_hidden());
    }
    let content = content.child(shell.grow(1.0).min_h(0.0));
    if let Some(titlebar) = titlebar {
        layer.push(titlebar);
    }
    // The kit's SplitView and Toolbar bands are window drag regions (they used
    // to be the titlebar). With the dedicated 32 pt titlebar above, only that
    // row may drag the window: transparent NoDrag hit shields cover the rest
    // of the toolbar band, the empty sidebar band and the strip above the main
    // card. They sit below every modal/menu layer and the titlebar, and touch
    // no interactive control (the toolbar's controls live in its own rail).
    let mut shields = drag_shields(cx);
    if !shields.is_empty() {
        shields.append(&mut layer);
        layer = shields;
    }
    let app = rune_kit::root(content, layer)
        // D-01/D-02: the window root takes Markdown files from another app. A
        // drag carrying none of them is stopped here rather than passed on, and
        // its drop says why. Wayland reports no external file drags (winit
        // 0.30); this is X11, Windows and macOS, plus the headless scripts.
        .accepts_files(crate::window::is_markdown_path)
        .on_drop_hover(|state: &mut WindowState, over, _: &mut Tx| state.drop.set_over(over))
        .on_drop_files(|state: &mut WindowState, files, tx| state.dropped_files(files, tx))
        .on_drop_rejected(|state: &mut WindowState, files, _: &mut Tx| state.dropped_files_rejected(files))
        // A-08: Escape and Tab close a menu and hand focus back to the tree.
        // Rune's menus take Escape themselves when they are modal; F-12's is
        // not (its Tab must close too), so the window handles both here. Every
        // other key falls through untouched.
        .on_key(|state: &mut WindowState, event, tx| {
            if event.key == rune::Key::Escape && state.left.is_peeking() {
                state.left.end_peek();
                return true;
            }
            // OI-213: annotate the block owning the reader's current text
            // selection. The command covers the caret/block case; this chord
            // is the selection path and never acts on an editor field.
            if event.is_command('m')
                && event.mods.shift
                && !event.mods.alt
                && state.active_tab().is_some_and(|tab| tab.view.mode == Mode::Viewer)
            {
                return state.annotate_selection(tx);
            }
            if state.browser_menu().is_some() && matches!(event.key, rune::Key::Escape | rune::Key::Tab) {
                state.close_browser_menu();
                tx.focus(crate::browser::BROWSER_TREE_KEY, false);
                return true;
            }
            // T-05: Delete/Backspace on a focused tab closes it through the same
            // dirty guard as the × button. The kit keys each tab slot
            // `t-tab-{id}`; a focused field eats the key before the window sees
            // it, so only a tab's own focus reaches this.
            if matches!(event.key, rune::Key::Delete | rune::Key::Backspace)
                && let Some(tab) =
                    tx.focused().and_then(|key| key.strip_prefix("t-")).and_then(crate::window::parse_tab_key)
            {
                state.request_close_tab(tab);
                state.apply_pending_scroll(tx);
                return true;
            }
            false
        });
    crate::titlebar::window_frame(app, cx, &kit)
}

/// OI-218/OI-235/OI-243: the top-level blocks a slide draws, capped at
/// `PRESENTATION_MAX_BYTES` of the slide's own source.
///
/// The cap used to clip and re-parse the slice, which lost footnote definitions
/// that lived on other slides. A slide is now drawn from the whole parsed
/// model, so the cap narrows the block range here and the renderer truncates
/// the boundary block inside the byte bound (`render_bounded_bytes`).
fn presentation_block_range(model: &lmdv_md::MdDoc, slide: &crate::presentation::Slide) -> std::ops::Range<usize> {
    let blocks = slide.blocks.clone();
    let cap_end = presentation_byte_limit(slide);
    let end = blocks
        .clone()
        .find(|index| model.block_spans.get(*index).is_some_and(|span| span.source.start >= cap_end))
        .unwrap_or(blocks.end);
    blocks.start..end.max(blocks.start)
}

/// The absolute source byte where a slide's content cap ends.
fn presentation_byte_limit(slide: &crate::presentation::Slide) -> usize {
    slide.source.start.saturating_add(PRESENTATION_MAX_BYTES)
}

/// Whether the slide's drawn content is cut by the byte cap: either a shown
/// block crosses the limit or a content block past the range was omitted.
fn presentation_truncated(
    model: &lmdv_md::MdDoc,
    slide: &crate::presentation::Slide,
    drawn: &std::ops::Range<usize>,
) -> bool {
    let limit = presentation_byte_limit(slide);
    for index in slide.blocks.clone() {
        let Some(block) = model.blocks.get(index) else { continue };
        if matches!(block, lmdv_md::Block::FootnoteDefs) {
            continue;
        }
        if !drawn.contains(&index) {
            return true;
        }
        if model.block_spans.get(index).is_some_and(|span| span.source.end > limit) {
            return true;
        }
    }
    false
}

/// The localized notice for a slide cut by `PRESENTATION_MAX_BYTES`.
fn presentation_truncated_notice() -> String {
    let kb = PRESENTATION_MAX_BYTES / 1000;
    lmdv_i18n::t!("pres.truncated", "kb" => kb)
}

/// OI-214: the native, full-window slide presentation.
///
/// The modal owns the keyboard: arrows and Page Up/Down step through the
/// slides built by [`crate::presentation::split`], Enter opens the source at
/// the slide's first heading, Escape closes. It renders the slide through the
/// normal `lmdv_render` pipeline from the whole parsed document model (OI-235),
/// limited to the slide's blocks — there is no webview and no document mutation
/// — and every key is trapped so the article behind it never scrolls.
fn presentation_overlay(state: &WindowState, cx: &Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    if !state.presentation.open {
        return;
    }
    let c = &kit.c;
    let slides = &state.presentation.slides;
    let index = state.presentation.index.min(slides.len().saturating_sub(1));
    let slide = slides.get(index);
    // OI-235: draw the slide from the whole parsed document model, narrowed to
    // this slide's blocks. Re-parsing only the source slice lost footnote
    // definitions that live on another slide; the renderer adds the generated
    // footnote section from the full model even when its block is outside the
    // range, so every reference resolves. Wires stay at their defaults: a slide
    // is read-only, and navigation/"Go to source" remain the only interactions.
    let owner = state.presentation.doc.and_then(|id| state.tabs.iter().find(|tab| tab.document_id() == Some(id)));
    let slide_view =
        match slide.and_then(|slide| owner.and_then(|tab| tab.view.reader.as_ref()).map(|model| (slide, model))) {
            Some((slide, model)) => {
                let blocks = presentation_block_range(model, slide);
                let look = state.current_appearance(cx.system_dark());
                let scale = cx.env().scale;
                let width = crate::settings::column_max_width(state.shared().prefs().reader.width)
                    .unwrap_or(reader::READER_MAX_WIDTH);
                let math = crate::math::WindowMath::new(&state.math, look.theme.text, scale);
                let doc_root = state
                    .presentation
                    .doc
                    .and_then(|id| state.shared.docs().get(id))
                    .and_then(|doc| state.document_root(&doc));
                let images = crate::images::WindowImages::new(
                    state.image_cell(),
                    state.window_waker(),
                    state.shared().is_headless(),
                    doc_root,
                    width.min(look.theme.image_max_width),
                    scale,
                );
                let mut options = lmdv_render::RenderOptions::new(width, &look.style, &math, &images);
                options.selectable = false;
                options.sticky_tables = false;
                let limit = presentation_byte_limit(slide);
                lmdv_render::render_bounded_bytes(model, &look.theme, &options, blocks, limit)
            }
            None => text(lmdv_i18n::t!("pres.empty").to_owned()).font(TextStyle::new(21.0, 400.0)).color(c.text_base),
        };
    let truncated = slide.is_some_and(|slide| {
        owner
            .and_then(|tab| tab.view.reader.as_ref())
            .is_some_and(|model| presentation_truncated(model, slide, &presentation_block_range(model, slide)))
    });
    let title = owner.map(Tab::title).unwrap_or_else(|| lmdv_i18n::t!("pres.title").to_owned());
    let counter = lmdv_i18n::format(
        lmdv_i18n::key("pres.slide"),
        &[("n", &(index.saturating_add(1))), ("total", &slides.len().max(1))],
    );
    let hint = lmdv_i18n::t!("pres.hint");

    let source = Button::new(lmdv_i18n::t!("pres.source").to_owned())
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.presentation_to_source(tx);
        })
        .build(kit)
        .key(PRESENTATION_SOURCE_KEY);
    let close = Button::new(lmdv_i18n::t!("pres.close").to_owned())
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .on_press(|state: &mut WindowState, tx: &mut Tx| state.close_presentation(tx))
        .build(kit)
        .key(PRESENTATION_CLOSE_KEY);

    let mut card = col()
        .key("presentation-card")
        .pin(Some(48.0), Some(48.0), Some(48.0), Some(48.0))
        .gap(12.0)
        .fill(c.bg_base)
        .border(1.0, c.border_base)
        .radius(10.0)
        .px(28.0)
        .py(20.0)
        .child(
            row()
                .key("presentation-heading")
                .gap(12.0)
                .items_center()
                .child(text(title).key("presentation-title").font(kit.ty.ui_medium).color(c.text_base).grow(1.0))
                .child(text(counter).key("presentation-counter").font(kit.ty.small).color(c.text_muted)),
        )
        .child(
            col()
                .key(PRESENTATION_SLIDE_KEY)
                .min_h(0.0)
                .grow(1.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(slide_view),
        );
    if truncated {
        card = card.child(
            text(presentation_truncated_notice())
                .key(PRESENTATION_TRUNCATED_KEY)
                .font(kit.ty.small)
                .color(c.text_muted),
        );
    }
    let card = card
        .child(text(hint).key("presentation-hint").font(kit.ty.small).color(c.text_faint))
        .child(row().key("presentation-actions").gap(8.0).justify_end().child(source).child(close));

    let scrim = el().key("presentation-scrim").absolute(0.0, 0.0).w_full().h_full().fill(c.bg_base).a11y_hidden();
    layer.push(
        el().key(PRESENTATION_KEY)
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .role("dialog")
            .label(lmdv_i18n::t!("pres.title"))
            .focusable(true)
            .no_focus_ring()
            .modal_tx(false, |state: &mut WindowState, tx: &mut Tx| state.close_presentation(tx))
            .on_key(|state: &mut WindowState, event, tx| state.presentation_key(event, tx))
            .child(scrim)
            .child(card),
    );
}

/// The preview block menu (E-04): “Edit from here” at the pointer, plus
/// Cancel. `rune_kit::context_menu` owns the modal's Escape/outside dismissal
/// and returns focus to its anchor (a zero-size element in the layer).
fn block_context_menu(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let open = state.block_menu().cloned();
    let point = open.as_ref().map(|menu| menu.point);
    let trigger = el().key(crate::preview_nav::BLOCK_MENU_ANCHOR).absolute(0.0, 0.0).size(0.0, 0.0);
    let mut menu = rune_kit::context_menu("block-menu", trigger, point);
    if let Some(block) = open.as_ref().map(|menu| menu.block.clone()) {
        // V-01: a block that draws a picture or diagram offers the preview
        // before the source-navigation item. Other blocks keep E-04's menu.
        if state.media_for_block(&block.key).is_some() {
            let media_block = block.key.clone();
            menu = menu.item(MenuItem::new(lmdv_i18n::t!("zoom.open")).on_select_tx(
                move |state: &mut WindowState, tx: &mut Tx| {
                    state.close_block_menu();
                    state.open_media_block(&media_block, tx);
                },
            ));
        }
        let copy = block.clone();
        let edit_block = block.clone();
        menu = menu.item(MenuItem::new(lmdv_i18n::t!("ctx.editHere")).on_select_tx(
            move |state: &mut WindowState, tx: &mut Tx| {
                state.close_block_menu();
                state.edit_from_here(&edit_block, tx);
            },
        ));
        // OI-096: copy the block's drawn text and its rich source range.
        if state.active_tab().is_some_and(|tab| tab.view.mode == Mode::Viewer) {
            menu = menu.item(MenuItem::new(lmdv_i18n::t!("share.copy")).on_select_tx(
                move |state: &mut WindowState, _tx: &mut Tx| {
                    state.close_block_menu();
                    if let Some((plain, source)) = state.block_selection_copy(&copy) {
                        state.start_rich_selection_copy(plain, source);
                    }
                },
            ));
        }
        // OI-204: a heading offers to copy its `file.md#section` link. The
        // block key identifies the heading in the parsed model; the pure
        // `anchor_link` helper builds the destination.
        let is_heading = state
            .active_tab()
            .filter(|tab| tab.view.mode == Mode::Viewer)
            .and_then(|tab| tab.view.reader.as_ref())
            .and_then(|model| {
                let index = model.block_spans.iter().position(|span| span.key == block.key)?;
                model.blocks.get(index).map(|entry| matches!(entry, lmdv_md::Block::Heading { .. }))
            })
            .unwrap_or(false);
        if is_heading {
            let heading_block = block.key.clone();
            menu = menu.item(MenuItem::new(lmdv_i18n::t!("ctx.copySectionLink")).on_select_tx(
                move |state: &mut WindowState, tx: &mut Tx| {
                    state.close_block_menu();
                    state.copy_block_heading_link(&heading_block, tx);
                },
            ));
        }
        // R-17: the reading view can start a find from the block under the
        // pointer; in edit mode Ctrl+F belongs to the source pane.
        if state.active_tab().is_some_and(|tab| tab.view.mode == Mode::Viewer) {
            menu =
                menu.item(MenuItem::new(lmdv_i18n::t!("ctx.findInDoc")).on_select_tx(
                    move |state: &mut WindowState, tx: &mut Tx| state.find_in_document_from_block_menu(tx),
                ));
        }
    }
    let menu = menu
        .item(MenuItem::new(lmdv_i18n::t!("msg.cancel")).on_select(|state: &mut WindowState| state.close_block_menu()))
        .on_close(|state: &mut WindowState| state.close_block_menu());
    let trigger = menu.build(kit, layer);
    layer.push(trigger);
}

/// The link context menu (OI-195): open here, in a new tab, in a new window,
/// or copy the address exactly as the Markdown wrote it. The placement rules
/// are the click's own (`LinkPlacement`), so the policy does not fork.
fn link_context_menu(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    if state.active_tab().is_none_or(|tab| tab.view.mode != Mode::Viewer) {
        return;
    }
    let Some(open) = state.link_menu() else { return };
    let dest = open.dest.clone();
    let point = open.point;
    let trigger = el().key("link-menu-anchor").absolute(0.0, 0.0).size(0.0, 0.0);
    let mut menu = rune_kit::context_menu("link-menu", trigger, Some(point)).min_width(240.0);
    for (label, placement) in [
        (lmdv_i18n::t!("ctx.openLink"), crate::links::LinkPlacement::Current),
        (lmdv_i18n::t!("ctx.openNewTab"), crate::links::LinkPlacement::ForegroundTab),
        (lmdv_i18n::t!("ctx.openNewWindow"), crate::links::LinkPlacement::NewWindow),
    ] {
        let target = dest.clone();
        menu = menu.item(MenuItem::new(label).on_select_tx(move |state: &mut WindowState, tx: &mut Tx| {
            state.close_link_menu();
            state.open_link_placed(&target, placement, tx);
        }));
    }
    let copied = dest.clone();
    let menu = menu.separator().item(MenuItem::new(lmdv_i18n::t!("ctx.copyLinkAddress")).on_select_tx(
        move |state: &mut WindowState, tx: &mut Tx| {
            state.close_link_menu();
            tx.copy(copied.clone());
            state.notice(lmdv_i18n::t!("msg.pathCopied"));
        },
    ));
    let menu = menu.on_close(|state: &mut WindowState| state.close_link_menu());
    let trigger = menu.build(kit, layer);
    layer.push(trigger);
}

/// The tab's context menu (T-21/T-22's menu path) and the “Move tab to
/// window…” chooser. Both are P4-02b's Wayland-safe substitute for dragging a
/// tab onto another window's strip; the drop itself is P4-02c.
fn tab_context_menu(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let Some(open) = state.tab_menu() else { return };
    let trigger = el().key("tab-menu-anchor").absolute(0.0, 0.0).size(0.0, 0.0);
    let mut menu = rune_kit::context_menu("tab-menu", trigger, Some(open.point));
    if open.chooser {
        menu = menu.group_label(lmdv_i18n::t!("tab.moveGroup"));
        let targets = state.window_targets();
        if targets.is_empty() {
            menu = menu.item(MenuItem::new(lmdv_i18n::t!("tab.noOtherWindows")).disabled(true));
        } else {
            for target in targets {
                let tab = open.tab;
                let target_id = target.id;
                menu = menu.item(MenuItem::new(target.title).on_select(move |state: &mut WindowState| {
                    state.close_tab_menu();
                    if let Err(error) = state.move_tab_to_window(tab, target_id) {
                        state.notice_kind(error, NoticeKind::Error);
                    }
                }));
            }
        }
        menu = menu.separator().item(
            MenuItem::new(lmdv_i18n::t!("msg.cancel")).on_select(|state: &mut WindowState| state.close_tab_menu()),
        );
    } else {
        let tab = open.tab;
        let point = open.point;
        let Some(current) = state.tab(tab) else {
            // The tab left between opening the menu and drawing it.
            let menu = menu.min_width(280.0).on_close(|state: &mut WindowState| state.close_tab_menu());
            let trigger = menu.build(kit, layer);
            layer.push(trigger);
            return;
        };
        let movable = state.can_move_tab(tab);
        let has_targets = !state.window_targets().is_empty();
        let several = state.tabs().len() > 1;
        let last = state.tabs().last().map(|tab| tab.id) == Some(tab);
        let path = current.document().and_then(|doc| doc.key.borrow().path().map(std::path::Path::to_path_buf));
        let pasted =
            current.document().is_some_and(|doc| matches!(*doc.key.borrow(), lmdv_core::DocumentKey::Untitled(_)));
        let can_reopen = state.can_reopen_tab();
        // First, as in a browser (O-14): the places this tab can go back or
        // forward to. The menu acts on the tab it was opened on; the keys keep
        // acting on the tab in front (OI-151).
        let can_back = state.nav_can_back_in(tab);
        let can_forward = state.nav_can_forward_in(tab);
        menu = menu
            .item(MenuItem::new(lmdv_i18n::t!("ctx.back")).shortcut("Alt+\u{2190}").disabled(!can_back).on_select_tx(
                move |state: &mut WindowState, tx: &mut Tx| {
                    state.close_tab_menu();
                    state.nav_back_in_tab(tab, tx);
                },
            ))
            .item(
                MenuItem::new(lmdv_i18n::t!("ctx.forward"))
                    .shortcut("Alt+\u{2192}")
                    .disabled(!can_forward)
                    .on_select_tx(move |state: &mut WindowState, tx: &mut Tx| {
                        state.close_tab_menu();
                        state.nav_forward_in_tab(tab, tx);
                    }),
            )
            .separator()
            // T-18: a new tab, then the tab's own document actions, each
            // present only for the tab kind that has it. T-04: the menu's New
            // tab opens after the tab it was opened on (`Ctrl+T` appends).
            .item(MenuItem::new(lmdv_i18n::t!("tab.newTab")).icon(&icons::PLUS).shortcut("Ctrl+T").on_select_tx(
                move |state: &mut WindowState, tx: &mut Tx| {
                    state.close_tab_menu();
                    state.new_start_tab_after(tab);
                    state.reveal_active_tab(tx);
                },
            ));
        if several {
            menu = menu.item(
                MenuItem::new(lmdv_i18n::t!("tab.moveToWindow")).icon(&icons::WINDOW).disabled(!movable).on_select(
                    move |state: &mut WindowState| {
                        state.close_tab_menu();
                        state.move_tab_to_new_window(tab);
                    },
                ),
            );
        }
        menu = menu.item(
            MenuItem::new(lmdv_i18n::t!("tab.moveToWindowMenu")).disabled(!movable || !has_targets).on_select(
                move |state: &mut WindowState| {
                    state.show_tab_window_menu(tab, Some(point));
                },
            ),
        );
        if path.is_some() || pasted {
            menu = menu.separator();
            if path.is_some() {
                menu = menu
                    .item(MenuItem::new(lmdv_i18n::t!("file.copyPath")).on_select_tx(
                        move |state: &mut WindowState, tx: &mut Tx| {
                            state.close_tab_menu();
                            state.copy_tab_path(tab, tx);
                        },
                    ))
                    .item(MenuItem::new(lmdv_i18n::t!("file.reveal")).icon(&icons::FOLDER).on_select(
                        move |state: &mut WindowState| {
                            state.close_tab_menu();
                            state.reveal_tab(tab);
                        },
                    ));
            }
            if pasted {
                menu = menu.item(MenuItem::new(lmdv_i18n::t!("tab.saveAs")).shortcut("Ctrl+S").on_select_tx(
                    move |state: &mut WindowState, tx: &mut Tx| {
                        state.close_tab_menu();
                        if state.activate_tab(tab) {
                            state.request_save_as_active(tx);
                        }
                    },
                ));
            }
        }
        menu = menu.separator().item(MenuItem::new(lmdv_i18n::t!("tab.closeTab")).shortcut("Ctrl+W").on_select_tx(
            move |state: &mut WindowState, tx: &mut Tx| {
                state.close_tab_menu();
                state.request_close_tab(tab);
                state.apply_pending_scroll(tx);
            },
        ));
        if several {
            menu = menu.item(MenuItem::new(lmdv_i18n::t!("tab.closeOthers")).on_select_tx(
                move |state: &mut WindowState, tx: &mut Tx| {
                    state.close_tab_menu();
                    state.close_other_tabs(tab);
                    state.apply_pending_scroll(tx);
                },
            ));
        }
        if !last {
            menu = menu.item(MenuItem::new(lmdv_i18n::t!("tab.closeRight")).on_select_tx(
                move |state: &mut WindowState, tx: &mut Tx| {
                    state.close_tab_menu();
                    state.close_tabs_to_the_right(tab);
                    state.apply_pending_scroll(tx);
                },
            ));
        }
        if can_reopen {
            menu = menu.separator().item(
                MenuItem::new(lmdv_i18n::t!("tab.reopen")).shortcut("Ctrl+Shift+T").on_select_tx(
                    |state: &mut WindowState, tx: &mut Tx| {
                        state.close_tab_menu();
                        if state.reopen_tab() {
                            state.apply_pending_scroll(tx);
                        }
                    },
                ),
            );
        }
    }
    let menu = menu.min_width(280.0).on_close(|state: &mut WindowState| state.close_tab_menu());
    let trigger = menu.build(kit, layer);
    layer.push(trigger);
}

fn main_body(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) -> El {
    col()
        .key("window-body")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(tab_band(state, cx, kit, layer))
        .child(el().key("tab-separator").w_full().h(1.0).fill(kit.c.border_muted))
        // H-06: the notice bar floats in the pane's top-centre overlay, not as
        // a strip at the window's foot; `content` stacks it with the reader's
        // find bar.
        .child(content(state, cx, kit, layer).grow(1.0).min_h(0.0))
}

/// The Share menu under its toolbar button (X-01, X-06).
fn share_menu(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) -> El {
    let icon = if state.share.flashing() { &icons::CHECK } else { &icons::SHARE };
    let button_size = toolbar_control_size(state.shared().prefs().toolbar_buttons);
    let button = IconButton::new(icon)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .expanded(state.share.menu_open)
        .disabled(state.active_document_id().is_none())
        .label(lmdv_i18n::t!("toolbar.share"))
        .help(lmdv_i18n::t!("keys.share"))
        .shortcut("Ctrl+Shift+E")
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("share.menu", tx);
        })
        .build(kit)
        .key(crate::share::TOOLBAR_KEY);
    let mut menu = Menu::new(crate::share::MENU_KEY)
        .trigger(button)
        .open(state.share.menu_open)
        .min_width(280.0)
        .placement(Placement::BottomEnd)
        .on_close(|state: &mut WindowState| state.close_share_menu());
    for item in crate::share::SHARE_ITEMS {
        let command = lookup_command(item.command);
        let enabled = command.is_some_and(|command| (command.enabled)(state));
        let checked = command.and_then(|command| command.checked).map(|checked| checked(state));
        let label = lmdv_i18n::text(lmdv_i18n::key(item.label)).to_owned();
        let hint = lmdv_i18n::text(lmdv_i18n::key(item.hint)).to_owned();
        let mut row = MenuItem::new(label).description(hint).disabled(!enabled);
        if item.checkbox {
            row = row.checked(checked.unwrap_or(false)).on_select_tx(|state: &mut WindowState, tx: &mut Tx| {
                let _ = state.run_command("share.toggle-break-h1", tx);
            });
        } else if enabled {
            let id = item.command;
            row = row.on_select_tx(move |state: &mut WindowState, tx: &mut Tx| {
                state.close_share_menu();
                let _ = state.run_command(id, tx);
            });
        }
        menu = menu.item(row);
    }
    menu.build(kit, layer)
}

/// The kit size for the toolbar's right-side buttons.
///
/// Small keeps today's look — the kit's default `Regular` for both icon and
/// text buttons — while Regular and Large step up to `Large` and `ExtraLarge`.
fn toolbar_control_size(size: ToolbarButtonSize) -> ControlSize {
    match size {
        ToolbarButtonSize::Small => ControlSize::Regular,
        ToolbarButtonSize::Regular => ControlSize::Large,
        ToolbarButtonSize::Large => ControlSize::ExtraLarge,
    }
}

fn toolbar(state: &WindowState, cx: &Cx<WindowState>, share: El, kit: &Kit) -> Toolbar {
    let c = &kit.c;
    let button_size = toolbar_control_size(state.shared().prefs().toolbar_buttons);
    // The document title lives in the window titlebar above; the toolbar keeps
    // its landmark label and the `lmdv` wordmark at the leading edge.
    let label = state.active_tab().map(Tab::full_title).unwrap_or_else(|| "lmdv".to_owned());
    let open = IconButton::new(&icons::FOLDER)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .label(crate::commands::strip_trailing_keys(lmdv_i18n::t!("toolbar.open")))
        .help(lmdv_i18n::t!("toolbar.openHint"))
        .shortcut("Ctrl+O")
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("file.open", tx);
        })
        .build(kit)
        .key("open-file-toolbar");
    let browser = IconButton::new(&rune_kit::shell::SIDEBAR)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .expanded(state.left.is_open())
        .label(crate::commands::strip_trailing_keys(lmdv_i18n::t!("toolbar.tree")))
        .help(lmdv_i18n::t!("toolbar.treeHint"))
        .shortcut("Ctrl+B")
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("view.toggle-browser", tx);
        })
        .build(kit)
        .key("toggle-browser");
    let outline = IconButton::new(&rune_kit::shell::INSPECTOR)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .expanded(state.right.is_open())
        .label(crate::commands::strip_trailing_keys(lmdv_i18n::t!("toolbar.toc")))
        .help(lmdv_i18n::t!("toolbar.tocHint"))
        .shortcut("Ctrl+I")
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("view.toggle-outline", tx);
        })
        .build(kit)
        .key("toggle-outline");
    let help = IconButton::new(&icons::HELP)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .label(crate::commands::strip_trailing_keys(lmdv_i18n::t!("toolbar.help")))
        .help(lmdv_i18n::t!("cmd.keys"))
        .shortcut("F1")
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("app.help", tx);
        })
        .build(kit)
        .key("help");
    let settings = IconButton::new(&icons::SETTINGS)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .expanded(state.settings_is_open())
        .label(crate::commands::strip_trailing_keys(lmdv_i18n::t!("toolbar.settings")))
        .help(lmdv_i18n::t!("toolbar.settingsHint"))
        .shortcut("Ctrl+,")
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("app.settings", tx);
        })
        .build(kit)
        .key(crate::settings::SETTINGS_TOOLBAR);
    let editing = state.active_tab().is_some_and(|tab| tab.view.mode == Mode::Editor);
    let edit = IconButton::new(if editing { &icons::BOOK } else { &icons::PENCIL })
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .expanded(editing)
        // A-03: the chord lives in the shortcut hint, not in the name.
        .label(crate::commands::strip_trailing_keys(if editing {
            lmdv_i18n::t!("toolbar.read")
        } else {
            lmdv_i18n::t!("toolbar.edit")
        }))
        .help(if editing { lmdv_i18n::t!("toolbar.readHint") } else { lmdv_i18n::t!("toolbar.editHint") })
        .shortcut("Ctrl+E")
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("edit.toggle", tx);
        })
        .build(kit)
        .key("edit-toggle");
    let preview = IconButton::new(&icons::PREVIEW)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .expanded(state.editor.preview_visible)
        .label(lmdv_i18n::t!("toolbar.preview"))
        .help(lmdv_i18n::t!("toolbar.previewHint"))
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            let _ = state.run_command("view.toggle-preview", tx);
        })
        .build(kit)
        .key(crate::edit_ui::PREVIEW_TOGGLE_KEY);

    // W-10: Save stays visible whenever a document is open, as the original's
    // toolbar does. In the reader it is a no-op, exactly like Ctrl+S there.
    let save_label = crate::commands::strip_trailing_keys(lmdv_i18n::t!("toolbar.save")).to_owned();
    let save = Button::new(save_label.clone())
        .variant(ButtonVariant::GhostMuted)
        .control_size(button_size)
        .disabled(state.active_document_id().is_none())
        .help(save_label)
        .shortcut("Ctrl+S")
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("file.save", tx);
        })
        .build(kit)
        .key("save-toolbar");
    // W-10's Aa opens the reading settings: Settings with the reader section's
    // size stepper focused. The visible caps stay "Aa" in every language; the
    // accessible name is the localized Reading settings.
    let reading = lmdv_i18n::t!("toolbar.reading").to_owned();
    let reading_settings = Button::new(reading.clone())
        .variant(ButtonVariant::GhostMuted)
        .control_size(button_size)
        .label_with(|font, ink| text("Aa").font(font).color(ink))
        .help(reading)
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("app.reading-settings", tx);
        })
        .build(kit)
        .key("reading-settings-toolbar");

    // W-07: the same per-window fact the palette's `view.pin` check reads.
    let pin = IconButton::new(&icons::PIN)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(button_size)
        .state(if state.pinned { State::Pressed } else { State::Rest })
        .expanded(state.pinned)
        .label(lmdv_i18n::t!("toolbar.pin"))
        .help(lmdv_i18n::t!("toolbar.pin"))
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("view.pin", tx);
        })
        .build(kit)
        .key("pin-toggle");

    // T-34: the toolbar's width comes from the last frame (the first frame
    // assumes it is wide, and the next corrects it before it is seen).
    let width = cx
        .layout_size("toolbar")
        .map(|size| size[0])
        .or_else(|| cx.layout_size("window-body").map(|size| size[0]))
        .unwrap_or(f32::INFINITY);
    let separators = width >= TOOLBAR_SEPARATORS_MIN;
    let core = width >= TOOLBAR_CORE_MIN;

    // W-10's order, tabs in their own band (OI-003): tree, Open, Edit, Save,
    // separator, Share, Aa, Pin, separator, Help, Outline. Settings keeps its
    // Ctrl+, place after the outline. The band keeps its a11y name.
    //
    // The trailing controls live in one `no_window_drag` rail: the kit Toolbar
    // band is a window drag region (it used to be the titlebar), but with the
    // dedicated 32 pt titlebar above only that row moves the window. The rail
    // covers the gaps between its controls so a bare press there stays put;
    // transparent layer shields cover the rest of the band, the empty sidebar
    // band and the 8 pt strip above the main card (see `drag_shields`).
    let mut rail = row().key("toolbar-rail").no_window_drag().h_full().center_y().gap(4.0).child(browser);
    if core {
        rail = rail.child(open);
    }
    rail = rail.child(edit).child(save);
    if separators {
        rail = rail.child(toolbar_separator(kit, "toolbar-separator-1"));
    }
    rail = rail.child(share).child(reading_settings).child(pin);
    if separators {
        rail = rail.child(toolbar_separator(kit, "toolbar-separator-2"));
    }
    if core {
        rail = rail.child(help);
    }
    rail = rail.child(outline).child(settings);
    if editing {
        rail = rail.child(preview);
    }
    if state.saved_flash() {
        rail = rail.child(text(lmdv_i18n::t!("msg.saved")).font(kit.ty.small).color(c.success.fg).key("saved-flash"));
    }
    Toolbar::new()
        .label(label)
        .leading(text("lmdv").font(TextStyle::new(14.0, 600.0)).color(c.text_muted))
        .trailing(rail)
}

/// A toolbar group's vertical rule (W-10); T-34 hides both under 720 points.
fn toolbar_separator(kit: &Kit, key: &'static str) -> El {
    el().key(key).w(1.0).h(16.0).fill(kit.c.border_muted).a11y_hidden()
}

/// Transparent `no_window_drag` shields over the kit bands that remain window
/// drag regions below the dedicated titlebar: the toolbar minus its trailing
/// control rail and the 8 pt strip above the main card. (The sidebar content
/// covers and no-drags its own band; see `sidebar_band`.) Placed as the first
/// overlay layer, so they sit above the shell and below menus, modals and the
/// titlebar. Geometry comes from the previous frame's layout, clipped to the
/// window (none on the first frame, when nothing can be dragged yet).
fn drag_shields(cx: &Cx<WindowState>) -> Vec<El> {
    let (win_w, win_h) = (cx.window_width(), cx.window_height());
    let mut shields = Vec::new();
    let mut shield = |key: &'static str, rect: [f32; 4]| {
        if !rect.iter().all(|v| v.is_finite()) {
            return;
        }
        let x0 = rect[0].max(0.0);
        let y0 = rect[1].max(0.0);
        let x1 = (rect[0] + rect[2]).min(win_w);
        let y1 = (rect[1] + rect[3]).min(win_h);
        if x1 - x0 > 0.25 && y1 - y0 > 0.25 {
            shields.push(el().key(key).absolute(x0, y0).w(x1 - x0).h(y1 - y0).no_window_drag().a11y_hidden());
        }
    };
    if let (Some(toolbar), Some(rail)) = (cx.layout("toolbar"), cx.layout("toolbar-rail")) {
        let leading_w = (rail[0] - toolbar[0]).max(0.0);
        shield("toolbar-drag-shield-leading", [toolbar[0], toolbar[1], leading_w, toolbar[3]]);
        let trailing_x = rail[0] + rail[2];
        let trailing_w = (toolbar[0] + toolbar[2] - trailing_x).max(0.0);
        shield("toolbar-drag-shield-trailing", [trailing_x, toolbar[1], trailing_w, toolbar[3]]);
    }
    if let Some(strip) = cx.layout("titlebar-strip") {
        shield("titlebar-strip-drag-shield", strip);
    }
    shields
}

fn tab_band(state: &WindowState, cx: &Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) -> El {
    // T-17: the live x is the viewport's actual offset, including scrolls the
    // kit owns (reveals, drag auto-scroll), so a translated wheel starts from
    // where the strip really is rather than where our last wheel left it.
    state.sync_strip_x(cx);
    let ids: Vec<String> = state.tabs().iter().map(|tab| tab_key(tab.id)).collect();
    let one_tab = state.tabs().len() == 1;
    let active = state.active_tab().map(|tab| tab_key(tab.id));
    let active_id = state.active_tab().map(|tab| tab.id);
    let items: Vec<TabItem<'_, WindowState>> = state
        .tabs()
        .iter()
        .zip(ids.iter())
        .map(|(tab, id)| {
            let tab_id = tab.id;
            let full = tab.full_title();
            // R-05: the reading time follows the active tab's name, in full while
            // it is the window's only tab, short among several, and only while
            // the strip has room to spare (T-35).
            let is_active = Some(tab.id) == active_id;
            let stats = tab.view.reading;
            // The card and the accessible description keep the full time while
            // editing, when the inline one is hidden (R-05); a dirty tab's card
            // says so instead (T-16), as the original's does.
            let described = if is_active && !tab.is_start() {
                if tab.view.dirty {
                    Some(lmdv_i18n::t!("tab.unsaved").to_owned())
                } else {
                    stats.map(|stats| stats.description())
                }
            } else {
                None
            };
            // A tab in hand, or while a pointer close froze the tabs' widths,
            // shows no time; the card keeps it (T-35), and the strip does not
            // move under the pointer.
            let inline = stats.filter(|_| {
                is_active
                    && tab.view.mode == Mode::Viewer
                    && !tab.is_start()
                    && state.drag.dragging().is_none()
                    && state.drag.width_lock.is_none()
            });
            let font = TextStyle { weight: kit.ty.ui_medium.weight, ..kit.ty.ui_compact };
            let meta = inline.map(|stats| if one_tab { stats.full() } else { stats.short() });
            let meta_width = meta.as_deref().map(|meta| rune::text::measure(meta, &[], font, None).0 + TAB_META_GAP);
            let on = tab.view.reading_meta.get();
            let strip_fits = meta_width.is_some_and(|meta_width| {
                match (cx.layout_size("tabs"), cx.layout_size("tabs-list")) {
                    (Some(strip), Some(list)) => {
                        crate::reading_meta::tab_meta_fits(strip[0], list[0], TAB_META_TRAILING, meta_width, on)
                    }
                    // The first frame has no layout yet: assume the window is
                    // wide, which the next frame corrects before it is drawn.
                    _ => true,
                }
            });
            let drawn = match (meta, strip_fits) {
                (Some(meta), true) => {
                    let title = tab.title();
                    let key = tab_key(tab.id);
                    // T-01/#6781: intrinsic-width tabs take the kit's content-width
                    // title path, so the pill is sized from the drawn label and the
                    // title row gets the pill minus its fixed furniture. Predict that
                    // slot from the label *with* the time rather than reusing the
                    // last frame's slot: after a T-35 pointer close the time is off,
                    // the tab shrinks to the bare name, and slot + meta width no
                    // longer fits the full label, so it never comes back.
                    let space =
                        match (cx.layout_size(&format!("t-{key}")), cx.layout_size(&format!("t-{key}/pill/title"))) {
                            (Some(pill), Some(title_rect)) => {
                                let furniture = crate::reading_meta::tab_title_furniture(pill[0], title_rect[0]);
                                let predicted = crate::reading_meta::predicted_title_space(
                                    &format!("{title}  {meta}"),
                                    font,
                                    furniture,
                                );
                                // Keep the fit function's contract (slot plus the meta
                                // width), so a label drawn while the time is already
                                // shown is byte-for-byte unchanged.
                                Some(predicted + meta_width.unwrap_or(0.0))
                            }
                            // No layout yet: the time comes with the next frame's width.
                            _ => None,
                        };
                    let label = match space {
                        Some(space) => crate::reading_meta::fit_tab_label(&title, &meta, space, font),
                        // No layout yet: the time comes with the next frame's width.
                        None => Some(format!("{title}  {meta}")),
                    };
                    if is_active {
                        tab.view.reading_meta.set(label.is_some());
                    }
                    label.unwrap_or(title)
                }
                _ => {
                    if is_active {
                        tab.view.reading_meta.set(false);
                    }
                    tab.title()
                }
            };
            // T-15: a tab opened behind carries the kit's Unread dot and one
            // ring for a short interval; activating it clears the mark. Unsaved
            // work is the stronger fact and keeps the Attention dot; a just-saved
            // tab (T-03) instead shows the kit's Saved check in the close slot.
            let pulse = tab.view.pulse.filter(|_| !is_active && !tab.view.dirty);
            let saved = state.tab_shows_saved_check(tab);
            let item = TabItem::new(id.clone(), drawn).closable(true).status(if tab.view.dirty {
                Some(TabItemStatus::Attention)
            } else if saved {
                Some(TabItemStatus::Saved)
            } else if pulse.is_some() {
                Some(TabItemStatus::Unread)
            } else {
                None
            });
            // Only the titlebar row moves the window (ADR-030): the tab keeps
            // its own click/reorder/tear handlers even when it is the only tab
            // (the close button, hover, focus and context menu are the kit's).
            let item = if let Some(pulse) = pulse { item.pulse(pulse.seq) } else { item };
            // T-03: the flash check is the tab's Saved status above, drawn by
            // the kit in the close slot; the leading mark stays the tab's kind
            // so the strip does not jump when the check comes and goes.
            let item = match &tab.source {
                TabSource::Start => item.icon(&icons::HOME),
                TabSource::Document(doc) => {
                    if matches!(*doc.key.borrow(), DocumentKey::Untitled(_)) {
                        // T-02: pasted text has the clipboard glyph, not the
                        // document one; the kind stays pasted in edit mode.
                        let tint = if is_active { kit.c.icon_base } else { kit.c.icon_muted };
                        item.avatar(
                            icon(&icons::CLIPBOARD, 16.0).key(format!("tab-clipboard-{}", tab_key(tab.id))).color(tint),
                        )
                    } else if tab.view.mode == Mode::Editor {
                        item.icon(&icons::PENCIL)
                    } else {
                        item.icon(&icons::DOCUMENT)
                    }
                }
            };
            item.decorate(move |el, _| {
                // A-05: the full name is the accessible label (the drawn title
                // may carry the shortened reading time), and every tab names
                // the shell it selects as its controlled panel. The title bar
                // and panes are the document's panel; the kit's `tablist` and
                // `tab` roles, selected state and roving focus stay untouched.
                let el =
                    el.label(full).controls(SHELL_KEY).on_secondary_press(move |state: &mut WindowState, point, _| {
                        state.show_tab_menu(tab_id, point);
                    });
                match described {
                    Some(described) => el.description(described.clone()).help(described),
                    None => el,
                }
            })
        })
        .collect();
    // T-34: under 560 points the strip's `+` gives way; Ctrl+T and the all-tabs
    // list keep working, so a narrow window can still open and reach tabs.
    let band_width = cx
        .layout_size("tab-band")
        .map(|size| size[0])
        .or_else(|| cx.layout_size("window-body").map(|size| size[0]))
        .unwrap_or(f32::INFINITY);
    let plus = (band_width >= TAB_PLUS_MIN).then(|| {
        IconButton::new(&icons::PLUS)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Regular)
            .label(lmdv_i18n::t!("tab.newTabHint"))
            .help(lmdv_i18n::t!("tab.newTab"))
            .shortcut("Ctrl+T")
            .on_press(|state: &mut WindowState, tx: &mut Tx| {
                state.run_command("file.new-tab", tx);
            })
            .build(kit)
            .key("new-tab")
    });
    // T-17: the ⌄ list follows the last tab once the tabs pass the strip's
    // viewport. The count and the strip's width predict overflow on the very
    // frame a tab is added; the laid-out rows confirm it once they exist. Its
    // menu is part of the trailing action so it anchors under the button; the
    // plus stays after it and keeps its place.
    let measured = crate::tab_list::strip_overflows(
        cx.layout_size(crate::tab_list::TAB_STRIP_SCROLL_KEY),
        cx.layout_size(crate::tab_list::TAB_STRIP_LIST_KEY),
    );
    let predicted =
        crate::tab_list::strip_will_overflow(cx.layout_size("tabs").map(|size| size[0]), state.tabs().len());
    let overflow = measured || predicted;
    let trailing = match (overflow, plus) {
        (true, Some(plus)) => {
            row().key("tab-strip-actions").gap(6.0).center_y().child(tab_list_button(state, kit, layer)).child(plus)
        }
        (true, None) => tab_list_button(state, kit, layer),
        (false, Some(plus)) => plus,
        (false, None) => el().size(0.0, 0.0).a11y_hidden(),
    };

    // T-01/T-19: the measured strip width and the kit's per-name width policy
    // size each tab from its own title (bounded by 28…224 pt) and scroll only
    // after every tab has given up what it can. While an export pins a document,
    // the strip gets no drag state at all, so a reorder or tear-out cannot start
    // — not only the drop is refused (OI-105).
    let dragging = state.export_pinned_document().is_none();
    let mut strip = TabStrip::new("tabs", TabOrientation::Horizontal)
        .tabs(items)
        .active(active.as_deref())
        .viewport_width(cx.layout_size("tabs").map(|size| size[0]))
        .intrinsic_widths(true)
        // D-04: keep the 5 pt reorder/click slop that was a patched constant;
        // upstream makes it an explicit `TabStrip` setting (default 4 pt).
        .drag_threshold(5.0)
        .close_icon(kit.glyph.close)
        .trailing_action(trailing)
        .label(lmdv_i18n::t!("tab.list"))
        .fill(kit.c.bg_base)
        .on_select(|state: &mut WindowState, id: &str, tx: &mut Tx| {
            if let Some(tab) = parse_tab_key(id) {
                state.activate_tab_with_tx(tab, tx);
            }
        })
        // T-16: after a 550 ms rest (at once from tab to tab) a floating card
        // names the document, its folder and its time or unsaved state.
        .on_hover(|state: &mut WindowState, id: &str, inside, tx| state.tab_hover_changed(id, inside, tx))
        .on_close(|state: &mut WindowState, id: &str, tx: &mut Tx| {
            if let Some(tab) = parse_tab_key(id) {
                state.request_close_tab(tab);
                state.apply_pending_scroll(tx);
            }
        })
        .on_reorder(|state: &mut WindowState, reorder, _| {
            state.reorder_tab(reorder.from, reorder.to);
        })
        .on_tear_move(|state: &mut WindowState, tear, _| {
            state.handle_tear_move(tear);
        })
        .on_tear_out(|state: &mut WindowState, tear, _| {
            state.handle_tear_out(tear);
        });
    if dragging {
        strip = strip
            .drag_state(&state.drag, |state: &mut WindowState| &mut state.drag)
            // X11 only: Wayland and headless strips keep no tear-out and the tab
            // menu is the substitute (T-20/T-21).
            .tear_out(state.tear_out_spec());
    }
    // A torn tab leaves the 28-point strip band, which the strip's scroll
    // viewport clips; the layered ghost floats over the window instead.
    let strip = strip.build_layered(kit, layer);
    // T-17: a plain vertical wheel translates to horizontal scroll; every
    // other wheel stays with the kit, so its fades, horizontal/Shift wheels
    // and momentum are untouched. The tab's own click/reorder/tear/close
    // handlers are on the kit's children and are not changed here.
    let strip = strip.on_wheel(|state: &mut WindowState, event, tx| state.strip_wheel(event, tx));

    // D-02: the last frame's tab band and tab rects turn a file drop's x into
    // the index its files are inserted at. The kit keys every built tab slot
    // `t-{id}`; the rects are in window points, as `Tx::drop_point` reports.
    let rects: Vec<(usize, [f32; 4])> = state
        .tabs()
        .iter()
        .enumerate()
        .filter_map(|(index, tab)| cx.window_layout(&format!("t-{}", tab_key(tab.id))).map(|rect| (index, rect)))
        .collect();
    state.drop.record_geometry(cx.window_layout("tab-band"), &rects);

    row().key("tab-band").w_full().h(40.0).px(8.0).center_y().child(strip.grow(1.0))
}

/// The strip's ⌄ control and its all-tabs list (T-17): every tab with the
/// front one marked ● and a file's folder as its hint, then New tab.
///
/// The list replaces the kit's own tab strip menu for overflow only; the rest
/// of the strip (fades, wheel, drag) stays the kit's. Choosing a tab closes the
/// list and brings that tab forward; New tab appends a start page, as the
/// original's list does (`src/tabs/strip.ts:796-815`).
fn tab_list_button(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) -> El {
    let button = IconButton::new(&icons::CHEVRON_DOWN)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Regular)
        .expanded(state.tab_list_is_open())
        .label(lmdv_i18n::t!("tab.allTabs"))
        .help(lmdv_i18n::t!("tab.allTabs"))
        .on_press(|state: &mut WindowState| state.toggle_tab_list())
        .build(kit)
        .key(crate::tab_list::TAB_LIST_BUTTON_KEY);
    let mut menu = Menu::new(crate::tab_list::TAB_LIST_MENU_KEY)
        .trigger(button)
        .open(state.tab_list_is_open())
        .min_width(280.0)
        .placement(Placement::BottomEnd)
        .on_close(|state: &mut WindowState| state.close_tab_list());
    let active = state.active_tab().map(|tab| tab.id);
    for tab in state.tabs() {
        let id = tab.id;
        let mut item = MenuItem::new(tab.full_title()).icon(match &tab.source {
            TabSource::Start => &icons::HOME,
            TabSource::Document(doc) if matches!(*doc.key.borrow(), DocumentKey::Untitled(_)) => &icons::CLIPBOARD,
            TabSource::Document(_) => &icons::DOCUMENT,
        });
        if let Some(folder) = tab.document().and_then(|document| {
            document.key.borrow().path().and_then(std::path::Path::parent).map(|parent| parent.to_path_buf())
        }) {
            item = item.description(folder.display().to_string());
        }
        if Some(id) == active {
            item = item.shortcut("\u{25cf}");
        }
        menu = menu.item(item.on_select_tx(move |state: &mut WindowState, tx: &mut Tx| {
            state.close_tab_list();
            state.activate_tab_with_tx(id, tx);
            state.reveal_active_tab(tx);
        }));
    }
    let menu = menu.separator().item(
        MenuItem::new(lmdv_i18n::t!("tab.newTab")).icon(&icons::PLUS).shortcut("Ctrl+T").on_select_tx(
            |state: &mut WindowState, tx: &mut Tx| {
                state.close_tab_list();
                state.new_start_tab();
                state.reveal_active_tab(tx);
            },
        ),
    );
    menu.build(kit, layer)
}

fn content(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) -> El {
    let mut pane = col()
        .key("content-pane")
        .w_full()
        .h_full()
        .min_h(0.0)
        // OI-230: the stats popup over a selection waits for the release. The
        // reader article and the editor's fields both sit inside this pane, so
        // one watcher hears every selection that could open the card. `Tx` has
        // no `text_selection` read in a view, so capture `backward` (the focus
        // end) here as well (the Rune selection-toolbar pattern).
        .on_selection_change(|state: &mut WindowState, change: &rune::SelectionChange, _: &mut Tx| {
            state.selection_stats_dragging = change.dragging();
            if let Some(selection) = change.selection() {
                state.selection_stats_backward = selection.backward();
            }
        })
        // OI-230: the drawn rect (after any ancestor `El::scale`) lets the
        // stats popup map Rune's selection layout boxes into window points.
        .on_drawn_layout(|state: &mut WindowState, rect| state.selection_surface_drawn.set(Some(rect)));
    pane = pane.child(match state.active_tab() {
        Some(tab @ Tab { source: TabSource::Document(_), .. }) => document_view(tab, state, cx, kit, layer),
        Some(Tab { source: TabSource::Start, .. }) | None => start_page(state, kit),
    });
    if let Some(top) = pane_top_overlay(state, kit) {
        pane = pane.child(top);
    }
    pane
}

/// H-06: the pane's top-centre messages.
///
/// The notice bar and the reader's floating find bar share one pinned column,
/// so they stack and never overlap whatever their heights are, and the notice
/// is first — the top centre of the pane. Both step below the section line
/// while it shows, as the find bar already did.
fn pane_top_overlay(state: &WindowState, kit: &Kit) -> Option<El> {
    let notice = state.ui.notice.as_ref();
    let viewer = state.active_tab().is_some_and(|tab| tab.view.mode == Mode::Viewer);
    let find =
        state.active_tab().filter(|tab| viewer && tab.view.reader_find.open).map(|tab| reader_find_bar(tab, kit));
    if notice.is_none() && find.is_none() {
        return None;
    }
    let top = if viewer && state.section_line.visible() { 10.0 + crate::section::SECTION_LINE_HEIGHT } else { 10.0 };
    let mut stack = col().key("pane-top-stack").pin(Some(0.0), Some(top), Some(0.0), None).items_center().gap(8.0);
    if let Some(notice) = notice {
        stack = stack.child(notice_bar(notice, kit));
    }
    if let Some(find) = find {
        stack = stack.child(find);
    }
    Some(stack)
}

fn start_page(state: &WindowState, kit: &Kit) -> El {
    let c = &kit.c;
    let open = Button::new(lmdv_i18n::t!("empty.open"))
        .icon(&icons::FOLDER)
        .variant(ButtonVariant::Outline)
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.run_command("file.open", tx);
        })
        .build(kit)
        .key("open-file");
    // H-01: the clipboard is the second way in; its hint names Ctrl+V.
    let paste = Button::new(lmdv_i18n::t!("empty.paste"))
        .icon(&icons::CLIPBOARD)
        .variant(ButtonVariant::Ghost)
        .help(lmdv_i18n::t!("empty.pasteHint"))
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            let _ = state.run_command("file.paste", tx);
        })
        .build(kit)
        .key("paste-clipboard");

    // H-03: the three tips are catalog messages with the help pages' inline
    // vocabulary (`<code>`, `<kbd>`), so they draw with the same code/keycap
    // styling as the guide.
    let mut tips = col().key("start-tips").w_full().max_w(430.0).gap(4.0);
    for (index, message) in
        [lmdv_i18n::t!("empty.tip1"), lmdv_i18n::t!("empty.tip2"), lmdv_i18n::t!("empty.tip3")].into_iter().enumerate()
    {
        tips = tips.child(
            crate::help::inline_el(&crate::help::message_inline(message), kit.ty.small, c.text_muted, kit)
                .key(format!("start-tip-{}", index + 1))
                .w_full()
                .align(Align::Center),
        );
    }
    let hint = crate::help::message_inline(lmdv_i18n::t!("empty.hint"));

    let page = col()
        .key("start-page")
        .w_full()
        .pt(44.0)
        .pb(28.0)
        .center()
        .gap(8.0)
        // H-01: the app's own mark (assets/lmdv.svg's page and bookmark).
        .child(icon(&icons::APP, 30.0).color(c.icon_muted).a11y_hidden())
        .child(text("lmdv").font(TextStyle::new(28.0, 650.0)).color(c.text_base))
        .child(text(lmdv_i18n::t!("start.tagline")).font(kit.ty.body).color(c.text_muted))
        .child(row().h(6.0))
        .child(
            text(lmdv_i18n::t!("empty.title")).key("empty-title").font(TextStyle::new(19.0, 600.0)).color(c.text_base),
        )
        .child(
            text(lmdv_i18n::t!("empty.lead"))
                .key("empty-lead")
                .font(kit.ty.body)
                .color(c.text_muted)
                .align(Align::Center),
        )
        .child(row().h(4.0))
        .child(row().key("start-actions").gap(8.0).center_y().child(open).child(paste))
        .child(row().h(4.0))
        .child(recents_panel(state, kit))
        .child(row().h(4.0))
        .child(tips)
        .child(row().h(6.0))
        .child(
            text(lmdv_i18n::t!("start.version", "version" => env!("CARGO_PKG_VERSION")))
                .key("start-version")
                .font(kit.ty.small)
                .color(c.text_faint),
        )
        .child(crate::help::inline_el(&hint, kit.ty.small, c.text_faint, kit).key("start-hint").align(Align::Center));

    col().key("start-page-scroll").w_full().h_full().scroll(ScrollSpec { stick_bottom: false }).child(page)
}

fn recents_panel(state: &WindowState, kit: &Kit) -> El {
    let c = &kit.c;
    let recents = state.shared().recents();
    let mut panel = col().key("recents").w_full().max_w(560.0).gap(4.0);
    if recents.is_empty() {
        panel = panel.child(
            text(lmdv_i18n::t!("start.noRecents"))
                .key("recents-empty")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full()
                .align(Align::Center),
        );
        return panel;
    }

    // H-02/P-05: the heading carries the Clear control that empties the list.
    panel = panel.child(
        row()
            .key("recents-head")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text(lmdv_i18n::t!("start.recentFiles"))
                    .key("recents-title")
                    .font(kit.ty.small_medium)
                    .color(c.text_muted)
                    .grow(1.0),
            )
            .child(
                Button::new(lmdv_i18n::t!("empty.clear"))
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .help(lmdv_i18n::t!("empty.clear"))
                    .on_press(|state: &mut WindowState| state.shared().clear_recents())
                    .build(kit)
                    .key("recents-clear"),
            ),
    );
    for (index, recent) in recents.iter().enumerate() {
        let path = recent.path.clone();
        let accessible = path.display().to_string();
        let mut line = row()
            .key(format!("recent-{index}"))
            .w_full()
            .gap(10.0)
            .center_y()
            .padding(8.0)
            .radius(kit.radius.md)
            .fill(c.layer_01)
            .border(1.0, c.border_muted)
            .role("button")
            .label(accessible)
            .focusable(true)
            .cursor(rune::Cursor::Pointer)
            .on_press(move |state: &mut WindowState, tx: &mut Tx| {
                // T-12: the same four placements as every other clickable
                // document: plain in front, Ctrl or middle behind,
                // Ctrl+Shift in front, Shift in a new window.
                let placement = crate::links::LinkPlacement::for_click(tx.mods(), tx.button());
                state.open_recent_placed(path.clone(), placement, tx);
            });
        // H-02/T-12: a middle click opens the file behind the current tab, as
        // the browser rows and palette files do.
        let background = recent.path.clone();
        line = line.on_middle_press(move |state: &mut WindowState, tx: &mut Tx| {
            let placement = crate::links::LinkPlacement::for_click(rune::Mods::default(), PointerButton::Middle);
            state.open_recent_placed(background.clone(), placement, tx);
        });
        line = line
            .child(icon(&icons::DOCUMENT, 16.0).color(c.icon_muted))
            .child(text(recent.name.clone()).font(kit.ty.ui_medium).color(c.text_base).truncate().grow(1.0));
        if !recent.dir.as_os_str().is_empty() {
            line = line.child(
                text(recent.dir.display().to_string()).font(kit.ty.small).color(c.text_faint).truncate().shrink(),
            );
        }
        if let Some(relative) = relative_time(recent.opened_at, state.ui.now_unix_ms) {
            line = line.child(text(relative).font(kit.ty.small).color(c.text_faint).shrink());
        }
        panel = panel.child(line);
    }
    panel
}

/// A compact age for a recent file (H-02): “just now”, “12 min”, “3 h”,
/// “yesterday”, then the localized short date.
///
/// The units are catalog plurals (`rel.minutes.one`/`.other`, …), so each
/// locale picks its own CLDR form; the number uses the locale's grouping.
fn relative_time(opened_at: u64, now: u64) -> Option<String> {
    if opened_at == 0 || now < opened_at {
        return None;
    }
    const MINUTES: lmdv_i18n::PluralKey = lmdv_i18n::plural_key("rel.minutes");
    const HOURS: lmdv_i18n::PluralKey = lmdv_i18n::plural_key("rel.hours");
    let unit = |key: lmdv_i18n::PluralKey, n: u64| {
        let count = lmdv_i18n::number(n as i64);
        lmdv_i18n::render(lmdv_i18n::plural(key, n), &[("n", &count)])
    };
    let seconds = (now - opened_at) / 1000;
    Some(match seconds {
        0..=59 => lmdv_i18n::t!("rel.justNow").to_owned(),
        60..=3_599 => unit(MINUTES, seconds / 60),
        3_600..=86_399 => unit(HOURS, seconds / 3_600),
        86_400..=172_799 => lmdv_i18n::t!("rel.yesterday").to_owned(),
        _ => crate::share::medium_date(opened_at / 1_000, lmdv_i18n::locale()),
    })
}

fn document_view(tab: &Tab, state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) -> El {
    let Some(doc) = tab.document() else { return start_page(state, kit) };
    let status = doc.status.borrow().clone();
    match status {
        DocStatus::Loading => status_card(kit, lmdv_i18n::t!("msg.loading"), lmdv_i18n::t!("msg.loadingDetail"), None),
        DocStatus::Error(message) => error_card(doc, &message, kit),
        DocStatus::Gone => gone_card(doc, kit),
        // The parsed article. A document whose first parse has not landed yet
        // shows a placeholder; a failed or oversized one keeps the source
        // preview (M-34). A tab in edit mode shows the source and its preview.
        DocStatus::Ready => {
            if tab.view.mode == Mode::Editor && tab.view.editor.is_some() {
                return editor_view(tab, doc, state, cx, kit, layer);
            }
            match &tab.view.reader {
                Some(model) => reader_pane(doc, model, tab, state, cx, kit),
                None => match &tab.view.reader_error {
                    Some(reason) => source_preview(doc, kit, Some(reason)),
                    None => status_card(
                        kit,
                        lmdv_i18n::t!("editor.preparingDocument"),
                        lmdv_i18n::t!("editor.previewDetail"),
                        None,
                    ),
                },
            }
        }
    }
}

/// Edit mode: source on the left, live preview on the right, with a draggable
/// divider; below 760 pt the source alone, with the preview one toggle away
/// (E-02).
fn editor_view(
    tab: &Tab,
    doc: &lmdv_core::Document,
    state: &WindowState,
    cx: &mut Cx<WindowState>,
    kit: &Kit,
    layer: &mut Vec<El>,
) -> El {
    let width = cx.layout_size("window-body").map_or(1100.0, |size| size[0]);
    let wide = width >= NARROW_SPLIT_WIDTH;
    let reduced = cx.is_reduced_motion();
    if !wide {
        // Below 760 pt the source is alone; its header's Preview button swaps
        // in the live preview, which has a Source button back (E-02).
        if !(state.editor.preview_narrow && state.editor.preview_visible) {
            return editor_surface(
                col()
                    .key("editor-single")
                    .w_full()
                    .h_full()
                    .min_h(0.0)
                    .child(source_editor(cx, tab, state, kit, true, layer)),
                reduced,
            );
        }
        let preview: El = match &tab.view.reader {
            Some(model) => reader_article(doc, model, tab, state, cx, kit),
            None => {
                status_card(kit, lmdv_i18n::t!("editor.preparingPreview"), lmdv_i18n::t!("editor.previewDetail"), None)
            }
        };
        let header = row()
            .key("preview-only-header")
            .w_full()
            .px(16.0)
            .py(8.0)
            .gap(8.0)
            .center_y()
            .child(text(lmdv_i18n::t!("editor.preview")).font(kit.ty.small_medium).color(kit.c.text_muted))
            .child(row().grow(1.0))
            .child(
                Button::new(lmdv_i18n::t!("editor.source"))
                    .variant(ButtonVariant::Ghost)
                    .on_press(|state: &mut WindowState| state.hide_narrow_preview())
                    .build(kit)
                    .key("editor-source-open"),
            );
        return editor_surface(
            col()
                .key("editor-preview-only")
                .w_full()
                .h_full()
                .min_h(0.0)
                .child(header)
                .child(el().w_full().h(1.0).fill(kit.c.border_muted))
                .child(col().grow(1.0).min_h(0.0).child(preview)),
            reduced,
        );
    }
    let show_preview = state.editor.preview_visible;
    let source = source_editor(cx, tab, state, kit, false, layer);
    if !show_preview {
        return editor_surface(col().key("editor-single").w_full().h_full().min_h(0.0).child(source), reduced);
    }

    let split = state.editor_split();
    let total = (width - 8.0).max(320.0);
    let divider = el()
        .key("editor-divider")
        .w(8.0)
        .h_full()
        .fill(kit.c.border_muted)
        .cursor(Cursor::ResizeColumn)
        .on_drag(move |state: &mut WindowState, drag: &mut rune::Drag, _: &mut Tx| match drag.phase {
            Phase::Down => drag.data = state.editor_split(),
            Phase::Move => state.set_editor_split(drag.data + drag.dx / total),
            Phase::Up => {}
        })
        .on_double_press(|state: &mut WindowState| state.set_editor_split(SPLIT_DEFAULT));

    let preview: El = match &tab.view.reader {
        Some(model) => reader_article(doc, model, tab, state, cx, kit),
        None => status_card(kit, lmdv_i18n::t!("editor.preparingPreview"), lmdv_i18n::t!("editor.previewDetail"), None),
    };
    editor_surface(
        row()
            .key("editor-split")
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(source.grow(split).min_w(0.0))
            .child(divider)
            .child(col().key("preview-pane").grow(1.0 - split).min_w(0.0).h_full().child(preview)),
        reduced,
    )
}

/// E-01: the editor surface fades in over 0.2 s when edit mode starts.
///
/// The transition is paint-only: the first frame lays out at its final place
/// and input is live at once. Rune lands every transition at its end under
/// Reduce Motion, and a Reduced Motion frame asks for `Transition::none()`
/// explicitly rather than relying on that.
fn editor_surface(surface: El, reduced: bool) -> El {
    surface.transition(if reduced { Transition::none() } else { Transition::opacity() })
}

/// The source field inside its scroll viewport (6.2).
fn source_editor(
    cx: &Cx<WindowState>,
    tab: &Tab,
    state: &WindowState,
    kit: &Kit,
    narrow: bool,
    layer: &mut Vec<El>,
) -> El {
    let c = &kit.c;
    let Some(editor) = tab.view.editor.as_ref() else {
        return status_card(
            kit,
            lmdv_i18n::t!("editor.notAvailable"),
            lmdv_i18n::t!("editor.notAvailableDetail"),
            None,
        );
    };
    // E-07: measure where the first visible source line sits. A view without a
    // preview (narrow source-only) leaves the preview geometry empty.
    state.clear_preview_geometry();
    let theme = SyntaxTheme::from_kit(kit);
    // E-37: the source is 87.5% of the reading size at a proportional line
    // height, in both the single field and the block fields. The Aa stepper
    // changes the preference; the next frame rebuilds the view and Rune
    // re-measures the field.
    let source_font = state.editor_metrics().field(kit.ty.mono);
    let caret = kit.c.text_accent;
    let caret_selection = kit.alpha(caret, 0.28);
    let spell_underline = c.danger.fg;
    let block_mode = editor.block_mode_active();
    // The visible field's own spans, so the visual-line measurement wraps at
    // the field's width with the faces it draws (E-07). The single field reuses
    // them below; block rows build their own and only the visible one is
    // measured here.
    let measured_spans = if block_mode {
        let index = state
            .editor
            .visible_blocks
            .as_ref()
            .map(|range| range.start)
            .or_else(|| editor.active_block())
            .unwrap_or(0);
        editor
            .block_editor()
            .and_then(|blocks| blocks.block(index))
            .map(|block| state.editor_block_spans(&block.edit, &theme, block.range.clone(), spell_underline))
            .unwrap_or_default()
    } else {
        state.editor_spans(tab, &editor.edit, &theme, None, spell_underline)
    };
    state.publish_editor_top(cx, &measured_spans, source_font);
    // OI-102: leave the row's live `on_layout` callback everything it needs to
    // re-measure a newly visible block after a virtual remount, in the frame
    // Rune deliberately skips `view`. All are copy values; the viewport's y only
    // changes on resize, which already re-runs the view.
    state.editor.row_probe.set(block_mode.then_some(crate::editor::scroll_sync::RowProbe {
        font: source_font,
        theme,
        underline: spell_underline,
        viewport_y: cx.layout(SOURCE_SCROLL_KEY).map_or(0.0, |view| view[1]),
    }));
    let field = if block_mode {
        el()
    } else {
        text_input(&editor.edit, source_font)
            .key("editor-source")
            .label(lmdv_i18n::t!("editor.markdownSource"))
            .caret(caret, caret_selection)
            .multi_caret_click(rune::MultiCaretClick::Primary)
            .w_full()
            .spans(measured_spans)
            .on_edit(|state: &mut WindowState| state.active_editor_edit())
            .on_input_change(|state: &mut WindowState, _| state.editor_changed())
            .on_input_key(|state: &mut WindowState, event, tx| state.editor_key(event, tx))
            // OI-174: append spelling suggestions to Rune's built-in field menu.
            .field_menu(
                |state: &mut WindowState, ctx, menu| {
                    state.build_spell_field_menu(ctx.hit_offset().unwrap_or(ctx.caret()), menu)
                },
                |state: &mut WindowState, id, ctx, tx| {
                    state.pick_spell_field_menu(id, ctx.hit_offset().unwrap_or(ctx.caret()), tx);
                },
            )
            // OI-216: a picture on the clipboard is planned here, stored on a
            // worker and inserted at the caret when the write succeeds; text
            // falls through to the field's own paste.
            .on_input_paste(|state: &mut WindowState, content, tx| state.editor_paste_asset_content(content, tx))
            // OI-216: an image dropped on the source is copied into `assets/`
            // on a worker. The window root keeps Markdown drops.
            .accepts_extensions(&lmdv_io::assets::IMAGE_EXTENSIONS)
            .on_drop_files(|state: &mut WindowState, files, tx| {
                state.editor_drop_asset_images(files, tx);
            })
            .on_submit(|state: &mut WindowState, _| state.editor_insert_newline())
    };

    let mut header = row()
        .key("editor-header")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .child(text(lmdv_i18n::t!("editor.source")).font(kit.ty.small_medium).color(c.text_muted))
        .child(
            text(counted(EDITOR_LINES, editor.line_count())).key("editor-lines").font(kit.ty.small).color(c.text_faint),
        );
    if block_mode {
        let blocks = editor.block_editor().map_or(0, |blocks| blocks.blocks().len());
        header = header
            .child(
                text(lmdv_i18n::t!("editor.blockMode")).key("editor-block-mode").font(kit.ty.small).color(c.text_faint),
            )
            .child(
                text(counted(EDITOR_BLOCKS, blocks)).key("editor-block-count").font(kit.ty.small).color(c.text_faint),
            );
    }
    header = header.child(row().grow(1.0));
    let updating =
        tab.view.preview_pending || tab.document().is_some_and(|doc| tab.view.reader_revision != Some(doc.revision()));
    if updating {
        header = header.child(
            text(lmdv_i18n::t!("editor.previewPending")).key("preview-pending").font(kit.ty.small).color(c.text_faint),
        );
    }
    if tab.view.disk_changed {
        header = header.child(
            text(lmdv_i18n::t!("editor.diskChanged")).key("disk-changed").font(kit.ty.small).color(c.warning.fg),
        );
    }
    header = header.child(
        IconButton::new(&icons::SEARCH)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .expanded(tab.view.find_bar.open)
            .label(lmdv_i18n::t!("cm.find"))
            .help(lmdv_i18n::t!("cmd.find"))
            .shortcut("Ctrl+F")
            .on_press(|state: &mut WindowState, tx: &mut Tx| {
                state.run_command("edit.find", tx);
            })
            .build(kit)
            .key("editor-find"),
    );
    if narrow {
        header = header.child(
            IconButton::new(&icons::PREVIEW)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label(lmdv_i18n::t!("editor.showPreview"))
                .on_press(|state: &mut WindowState| state.show_narrow_preview())
                .build(kit)
                .key("editor-preview-open"),
        );
    } else {
        header = header.child(
            IconButton::new(&icons::PREVIEW)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .expanded(state.editor.preview_visible)
                .label(lmdv_i18n::t!("toolbar.preview"))
                .on_press(|state: &mut WindowState, tx: &mut Tx| {
                    let _ = state.run_command("view.toggle-preview", tx);
                })
                .build(kit)
                .key("editor-preview-toggle"),
        );
    }

    let mut pane = col().key("editor-pane").w_full().h_full().min_w(0.0).min_h(0.0).child(header);
    // P6-PREF: the Editor section's format-bar switch hides the bar (and its
    // rule) without leaving a gap. The keymap and slash menu keep working.
    if state.shared().prefs().editor.format_bar {
        pane = pane.child(el().w_full().h(1.0).fill(c.border_muted)).child(format_bar(tab, state, kit, layer));
    }
    if tab.view.find_bar.open {
        pane = pane.child(find_bar(tab, state, kit));
    }
    if let Some(goto) = state.editor.goto_line.as_ref() {
        pane = pane.child(goto_line_bar(goto, kit));
    }
    if let Some(menu) = state.slash_menu() {
        // E-28: place the panel at the caret's line when the focused field has
        // reported one. The read also re-runs this view when the caret moves,
        // so the panel follows typing. The first frame (no measured caret yet)
        // keeps the panel under the bar, as before.
        let field_key = if block_mode {
            editor.active_block().map(crate::block_ui::block_field_key)
        } else {
            Some(SOURCE_FIELD_KEY.to_owned())
        };
        let caret_rect = field_key.as_deref().and_then(|key| cx.caret(key));
        state.editor.slash_anchor.set(caret_rect);
        match caret_rect {
            Some(caret) => {
                const SLASH_ANCHOR: &str = "slash-menu-anchor";
                layer.push(el().key(SLASH_ANCHOR).absolute(caret[0], caret[1] + caret[3]).size(0.0, 0.0));
                let panel = slash_menu_view(kit, menu).w(280.0);
                layer.push(rune_kit::popover::anchored(kit, panel, SLASH_ANCHOR, Placement::BottomStart, 2.0));
            }
            None => pane = pane.child(slash_menu_view(kit, menu)),
        }
    }
    if let Some(menu) = state.wiki_menu() {
        let field_key = if block_mode {
            editor.active_block().map(crate::block_ui::block_field_key)
        } else {
            Some(SOURCE_FIELD_KEY.to_owned())
        };
        let caret_rect = field_key.as_deref().and_then(|key| cx.caret(key));
        match caret_rect {
            Some(caret) => {
                const WIKI_ANCHOR: &str = "wiki-menu-anchor";
                layer.push(el().key(WIKI_ANCHOR).absolute(caret[0], caret[1] + caret[3]).size(0.0, 0.0));
                let panel = wiki_menu_view(kit, menu).w(280.0);
                layer.push(rune_kit::popover::anchored(kit, panel, WIKI_ANCHOR, Placement::BottomStart, 2.0));
            }
            None => pane = pane.child(wiki_menu_view(kit, menu)),
        }
    }
    let body = if block_mode {
        // One virtualized field per blank-line block (ADR-016): the mounted
        // window is all that builds, so a 100k-block document types like a
        // short one. Rows are keyed by index, which is also the field's key.
        let count = editor.block_editor().map_or(0, |blocks| blocks.blocks().len());
        col()
            .key("editor-blocks")
            .w_full()
            .px(20.0)
            .py(crate::editor::scroll_sync::EDITOR_PAD_TOP)
            .growth(GrowthSpec::default())
            .virtual_rows_version(count)
            .virtual_rows(
                count,
                crate::block_ui::BLOCK_ROW_ESTIMATE,
                |_: &WindowState, index| crate::block_ui::block_field_key(index).into(),
                move |state: &WindowState, index| {
                    block_field_row(state, index, source_font, theme, caret, caret_selection, spell_underline)
                },
            )
            // E-07: the first visible row anchors the source line mapping; the
            // view re-runs once per row crossing to measure its geometry.
            .on_visible_rows(|state: &mut WindowState, range| state.note_visible_blocks(range))
    } else {
        col().key("editor-body").w_full().px(20.0).py(crate::editor::scroll_sync::EDITOR_PAD_TOP).child(field)
    };
    let scroll = state.editor.scroll.clone();
    // E-34: blank space after the last line, so the source can scroll past its
    // end and the preview can follow to the document's end.
    let viewport_height = cx.layout_size(SOURCE_SCROLL_KEY).map_or(0.0, |size| size[1]);
    let tail = crate::editor::scroll_sync::tail_space(viewport_height);
    // Only this window draws the source offset; waking it is enough.
    let waker = state.window_waker();
    pane.child(el().w_full().h(1.0).fill(c.border_muted)).child(
        col()
            .key("editor-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
            // The source's offset is the only input of E-07's one-way sync.
            // `on_scroll_offset` cannot commit, so it records the report and
            // wakes `poll`; the preview is never read back.
            .on_scroll_offset(move |at| {
                scroll.set(reader::ScrollSnapshot::from_pos(at));
                waker();
            })
            .child(body)
            .child(el().key("editor-tail").w_full().h(tail).a11y_hidden()),
    )
}

/// One block row: a full-width source field bound to `block`, with its own
/// syntax spans. The virtual row gives it the `editor-block-{index}` key, so
/// `Tx::focus` and `scroll_into_view` address the field.
fn block_field_row(
    state: &WindowState,
    index: usize,
    font: TextStyle,
    theme: SyntaxTheme,
    caret: Color,
    selection: Color,
    underline: Color,
) -> El {
    let Some(block) = state
        .active_tab()
        .and_then(|tab| tab.view.editor.as_ref())
        .and_then(|editor| editor.block_editor())
        .and_then(|blocks| blocks.block(index))
    else {
        return el().h(0.0);
    };
    let spans = state.editor_block_spans(&block.edit, &theme, block.range.clone(), underline);
    text_input(&block.edit, font)
        .label(lmdv_i18n::t!("editor.markdownBlock", "n" => index + 1))
        .caret(caret, selection)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .w_full()
        .spans(spans)
        .pb(crate::block_ui::BLOCK_ROW_GAP)
        // OI-102: measure the row where layout put it, including after a
        // virtual remount in a commit that skips `view`. `live_only` keeps this
        // from re-running the view on every scroll frame.
        .on_layout_tx(move |state: &mut WindowState, rect, tx| {
            state.note_block_row_layout(index, rect);
            tx.live_only();
        })
        .on_edit(move |state: &mut WindowState| state.active_block_edit(index))
        .on_input_change(move |state: &mut WindowState, tx| state.block_changed(index, tx))
        // OI-174: spelling suggestions in block mode too.
        .field_menu(
            |state: &mut WindowState, ctx, menu| {
                state.build_spell_field_menu(ctx.hit_offset().unwrap_or(ctx.caret()), menu)
            },
            |state: &mut WindowState, id, ctx, tx| {
                state.pick_spell_field_menu(id, ctx.hit_offset().unwrap_or(ctx.caret()), tx);
            },
        )
        .on_input_key(move |state: &mut WindowState, event, tx| {
            state.wiki_menu_key(event, tx) || state.block_key(index, event, tx) || state.editor_key(event, tx)
        })
        // OI-216: the same worker-backed picture paste and image drop as the
        // single field.
        .on_input_paste(|state: &mut WindowState, content, tx| state.editor_paste_asset_content(content, tx))
        .accepts_extensions(&lmdv_io::assets::IMAGE_EXTENSIONS)
        .on_drop_files(|state: &mut WindowState, files, tx| {
            state.editor_drop_asset_images(files, tx);
        })
        // A plain Return is consumed by `block_key`; this is the safety net
        // if a platform path reaches submit instead, so it never presses the
        // window's default button.
        .on_submit(move |state: &mut WindowState, tx| {
            state.editor.block_kind = lmdv_edit::BlockEditKind::Typing;
            state.active_block_edit(index).insert("\n");
            state.block_changed(index, tx);
        })
}

/// The format bar above the source (E-22): inline marks, headings and the
/// block/list groups. Buttons dispatch the same commands as the keymap and the
/// `/` menu; their pressed state comes from the selection.
///
/// E-22's two dropdowns sit after the list buttons: **Insert** owns the block
/// inserts (the bar no longer repeats them as eight buttons) and **Tools** owns
/// find/replace, go-to-line, the line commands and spellcheck. The slash menu
/// and the keymap keep their own paths to the same commands.
fn format_bar(tab: &Tab, state: &WindowState, kit: &Kit, layer: &mut Vec<El>) -> El {
    let c = &kit.c;
    let format = crate::edit_ui::format_state(tab);
    let inline = row()
        .key("format-inline")
        .w_full()
        .px(10.0)
        .py(3.0)
        .gap(2.0)
        .center_y()
        .child(format_button("B", lmdv_i18n::t!("cmd.bold"), "Ctrl+B", "edit.bold", format.bold, kit))
        .child(format_button("I", lmdv_i18n::t!("cmd.italic"), "Ctrl+I", "edit.italic", format.italic, kit))
        .child(format_button("S", lmdv_i18n::t!("cmd.strike"), "Ctrl+Shift+X", "edit.strike", format.strike, kit))
        .child(format_button("Code", lmdv_i18n::t!("cmd.code"), "Ctrl+Shift+M", "edit.code", format.code, kit))
        .child(format_button("Link", lmdv_i18n::t!("cmd.link"), "Ctrl+K", "edit.link", false, kit))
        .child(group_divider(kit))
        .child(format_button("Text", lmdv_i18n::t!("cmd.paragraph"), "", "edit.paragraph", format.heading == 0, kit))
        .child(format_button("H1", lmdv_i18n::t!("cmd.h1"), "Ctrl+1", "edit.heading-1", format.heading == 1, kit))
        .child(format_button("H2", lmdv_i18n::t!("cmd.h2"), "Ctrl+2", "edit.heading-2", format.heading == 2, kit))
        .child(format_button("H3", lmdv_i18n::t!("cmd.h3"), "Ctrl+3", "edit.heading-3", format.heading == 3, kit));
    let insert = format_menu_button(
        FormatMenu::Insert,
        FORMAT_INSERT_MENU_KEY,
        lmdv_i18n::t!("fb.insert"),
        lmdv_i18n::t!("fb.insertHint"),
        &crate::edit_ui::FORMAT_INSERT_ROWS,
        state,
        kit,
        layer,
    );
    let tools = format_menu_button(
        FormatMenu::Tools,
        FORMAT_TOOLS_MENU_KEY,
        lmdv_i18n::t!("fb.tools"),
        lmdv_i18n::t!("fb.toolsHint"),
        &crate::edit_ui::FORMAT_TOOLS_ROWS,
        state,
        kit,
        layer,
    );
    let blocks = row()
        .key("format-blocks")
        .w_full()
        .px(10.0)
        .py(3.0)
        .gap(2.0)
        .center_y()
        .child(format_button("•", lmdv_i18n::t!("cmd.bullet"), "", "edit.list-bullet", format.bullet, kit))
        .child(format_button("1.", lmdv_i18n::t!("cmd.ordered"), "", "edit.list-ordered", format.ordered, kit))
        .child(format_button("[ ]", lmdv_i18n::t!("cmd.task"), "", "edit.list-task", format.task, kit))
        .child(format_button(">", lmdv_i18n::t!("cmd.quote"), "", "edit.quote", format.quote, kit))
        .child(group_divider(kit))
        .child(insert)
        .child(tools)
        .child(row().grow(1.0))
        .child(
            // E-22's hint is plain text: `fb.slashHint` carries `<kbd>` markup
            // for the help pages, which `text()` would draw literally.
            text(lmdv_i18n::t!("fb.slashPlain"))
                .key("format-hint")
                .font(kit.ty.small)
                .color(c.text_faint)
                .truncate()
                .shrink(),
        );
    col().key("format-bar").w_full().child(inline).child(blocks).child(el().w_full().h(1.0).fill(c.border_muted))
}

/// The keys of the format bar's two dropdown surfaces (E-22).
pub const FORMAT_INSERT_MENU_KEY: &str = "format-insert";
/// The Tools dropdown.
pub const FORMAT_TOOLS_MENU_KEY: &str = "format-tools";

/// One format-bar dropdown: its trigger stays in the bar, the rows mount in the
/// window's layer like every other menu. A chosen row closes the menu and runs
/// the same command the keymap and the `/` menu use.
#[allow(clippy::too_many_arguments)]
fn format_menu_button(
    menu: FormatMenu,
    key: &'static str,
    label: &str,
    hint: &str,
    rows: &[FormatMenuRow],
    state: &WindowState,
    kit: &Kit,
    layer: &mut Vec<El>,
) -> El {
    let open = state.format_menu() == Some(menu);
    let name = label.to_owned();
    let button = Button::new(label.to_owned())
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .expanded(open)
        .help(hint.to_owned())
        // A downward chevron marks a dropdown; the label keeps the name.
        .label_with(move |font, ink| {
            row()
                .gap(4.0)
                .items_center()
                .child(text(name.clone()).font(font).color(ink))
                .child(text("⌄").font(font).color(ink))
        })
        .on_press(move |state: &mut WindowState| state.toggle_format_menu(menu));
    let trigger = button.build(kit).key(key);
    let mut surface = Menu::new(key)
        .trigger(trigger)
        .open(open)
        .placement(Placement::BottomStart)
        .min_width(250.0)
        .on_close(|state: &mut WindowState| state.close_format_menu());
    let separators: &[usize] =
        if menu == FormatMenu::Tools { &[3, crate::edit_ui::FORMAT_TOOLS_ROWS.len() - 1] } else { &[] };
    for (index, row) in rows.iter().enumerate() {
        if separators.contains(&index) {
            surface = surface.separator();
        }
        let mut item = MenuItem::new(row.label()).disabled(format_menu_row_disabled(*row, state));
        if let Some(shortcut) = row.shortcut() {
            item = item.shortcut(shortcut);
        }
        if let Some(checked) = format_menu_row_checked(*row, state) {
            item = item.checked(checked);
        }
        let row = *row;
        surface = surface.item(item.on_select_tx(move |state: &mut WindowState, tx: &mut Tx| {
            state.run_format_menu_row(row, tx);
        }));
    }
    surface.build(kit, layer)
}

/// E-SPELL's Tools row is disabled without a dictionary, as the Settings row is
/// hidden without one.
fn format_menu_row_disabled(row: FormatMenuRow, state: &WindowState) -> bool {
    row == FormatMenuRow::Spellcheck && state.spell_availability().is_none()
}

/// The pressed state a checkable menu row shows, if it is one.
fn format_menu_row_checked(row: FormatMenuRow, state: &WindowState) -> Option<bool> {
    match row {
        FormatMenuRow::Spellcheck => Some(state.shared().prefs().editor.spellcheck),
        _ => None,
    }
}

/// One format-bar button: a compact visible glyph and the full accessible
/// label. `expanded` gives the ghost variant its pressed fill.
fn format_button(
    visible: &str,
    label: impl Into<String>,
    shortcut: &'static str,
    command: &'static str,
    active: bool,
    kit: &Kit,
) -> El {
    let label = label.into();
    let visible = visible.to_owned();
    let mut button = rune_kit::Button::new(label.clone())
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .expanded(active)
        .help(label)
        .label_with(move |font, ink| text(visible.clone()).font(font).color(ink))
        .on_press(move |state: &mut WindowState, tx: &mut Tx| {
            let _ = state.run_command(command, tx);
        });
    if !shortcut.is_empty() {
        button = button.shortcut(shortcut);
    }
    button.build(kit).key(format!("format-{command}"))
}

fn group_divider(kit: &Kit) -> El {
    el().w(1.0).h(16.0).mx(3.0).fill(kit.c.border_muted)
}

/// The find/replace bar above the source (E-20). `Ctrl+F` shows the find row;
/// `Ctrl+H` adds the replace row. The match count or the regex error sits
/// beside the query.
fn find_bar(tab: &Tab, state: &WindowState, kit: &Kit) -> El {
    let c = &kit.c;
    let Some(editor) = tab.view.editor.as_ref() else {
        return el().key("find-bar");
    };
    let find = &editor.find;
    let bar = &tab.view.find_bar;
    let query = text_input(&bar.query, kit.ty.ui)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key(crate::edit_ui::FIND_QUERY_KEY)
        .single_line()
        .label(lmdv_i18n::t!("cm.find"))
        .placeholder(lmdv_i18n::t!("find.placeholder"), c.text_faint)
        .w(190.0)
        .on_edit(|state: &mut WindowState| state.active_find_edit(FindField::Query))
        .on_input_change(|state: &mut WindowState, _| state.find_query_changed())
        .on_input_key(|state: &mut WindowState, event, tx| state.find_key(FindField::Query, event, tx));

    let count: El = if let Some(error) = state.find_error() {
        row()
            .key("find-count")
            .grow(1.0)
            .child(text(error).key("find-error").font(kit.ty.small).color(c.danger.fg).truncate())
    } else if find.query.is_empty() {
        row().key("find-count").grow(1.0)
    } else if find.matches.is_empty() {
        text(lmdv_i18n::t!("pane.noMatches")).key("find-count").font(kit.ty.small).color(c.text_faint).grow(1.0)
    } else {
        text(format!("{} / {}", find.current + 1, find.matches.len()))
            .key("find-count")
            .font(kit.ty.small)
            .color(c.text_muted)
            .grow(1.0)
    };

    let previous = find_option_button(
        "↑",
        lmdv_i18n::t!("find.prev"),
        "Shift+Enter",
        "edit.find-previous",
        false,
        kit,
        |state, tx| state.find_prev_cmd(tx),
    );
    let next =
        find_option_button("↓", lmdv_i18n::t!("find.next"), "Enter", "edit.find-next", false, kit, |state, tx| {
            state.find_next_cmd(tx)
        });
    let case =
        find_toggle_button("find-case", "Aa", lmdv_i18n::t!("cm.matchCase"), find.case_sensitive, kit, |state, _| {
            state.toggle_find_case()
        });
    let whole =
        find_toggle_button("find-whole-word", "W", lmdv_i18n::t!("cm.byWord"), find.whole_word, kit, |state, _| {
            state.toggle_find_whole_word()
        });
    let regex = find_toggle_button("find-regex", ".*", lmdv_i18n::t!("cm.regexp"), find.regex, kit, |state, _| {
        state.toggle_find_regex()
    });
    let close = rune_kit::Button::new(lmdv_i18n::t!("cm.close"))
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .help(lmdv_i18n::t!("find.close"))
        .on_press(|state: &mut WindowState, tx: &mut Tx| state.close_find(tx))
        .build(kit)
        .key("find-close");

    let query_row = row()
        .key("find-row")
        .w_full()
        .px(10.0)
        .py(4.0)
        .gap(4.0)
        .center_y()
        .child(text(lmdv_i18n::t!("cm.find")).font(kit.ty.small).color(c.text_muted))
        .child(query)
        .child(count)
        .child(previous)
        .child(next)
        .child(case)
        .child(whole)
        .child(regex)
        .child(close);

    let mut stack = col().key("find-bar").w_full().fill(c.layer_01).child(query_row);
    if find.replace_open {
        let replace = text_input(&bar.replace, kit.ty.ui)
            .multi_caret_click(rune::MultiCaretClick::Primary)
            .key(crate::edit_ui::FIND_REPLACE_KEY)
            .single_line()
            .label(lmdv_i18n::t!("cm.replace"))
            .placeholder(lmdv_i18n::t!("cm.replace"), c.text_faint)
            .w(190.0)
            .on_edit(|state: &mut WindowState| state.active_find_edit(FindField::Replace))
            .on_input_change(|state: &mut WindowState, _| state.find_replace_changed())
            .on_input_key(|state: &mut WindowState, event, tx| state.find_key(FindField::Replace, event, tx));
        let replace_one = rune_kit::Button::new(lmdv_i18n::t!("cm.replaceOne"))
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .disabled(find.matches.is_empty())
            .on_press(|state: &mut WindowState, tx: &mut Tx| state.replace_current_cmd(tx))
            .build(kit)
            .key("find-replace-one");
        let replace_all = rune_kit::Button::new(lmdv_i18n::t!("cm.replaceAll"))
            .variant(ButtonVariant::Outline)
            .control_size(ControlSize::Small)
            .disabled(find.matches.is_empty())
            .on_press(|state: &mut WindowState, _tx: &mut Tx| state.replace_all_cmd())
            .build(kit)
            .key("find-replace-all");
        stack = stack.child(
            row()
                .key("replace-row")
                .w_full()
                .px(10.0)
                .pb(4.0)
                .gap(4.0)
                .center_y()
                .child(text(lmdv_i18n::t!("cm.replace")).font(kit.ty.small).color(c.text_muted))
                .child(replace)
                .child(row().grow(1.0))
                .child(replace_one)
                .child(replace_all),
        );
    }
    stack
}

fn find_toggle_button(
    key: &'static str,
    visible: &str,
    label: impl Into<String>,
    active: bool,
    kit: &Kit,
    action: impl Fn(&mut WindowState, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    let visible = visible.to_owned();
    rune_kit::Button::new(label.clone())
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .expanded(active)
        .help(label)
        .label_with(move |font, ink| text(visible.clone()).font(font).color(ink))
        .on_press(move |state: &mut WindowState, tx: &mut Tx| action(state, tx))
        .build(kit)
        .key(key)
}

fn find_option_button(
    visible: &str,
    label: impl Into<String>,
    shortcut: &'static str,
    key: &'static str,
    active: bool,
    kit: &Kit,
    action: impl Fn(&mut WindowState, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    let visible = visible.to_owned();
    rune_kit::Button::new(label.clone())
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .expanded(active)
        .help(label)
        .shortcut(shortcut)
        .label_with(move |font, ink| text(visible.clone()).font(font).color(ink))
        .on_press(move |state: &mut WindowState, tx: &mut Tx| action(state, tx))
        .build(kit)
        .key(key)
}

/// The go-to-line prompt (E-31).
fn goto_line_bar(goto: &GotoLine, kit: &Kit) -> El {
    let c = &kit.c;
    let field = text_input(&goto.input, kit.ty.ui)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key(crate::edit_ui::GOTO_FIELD_KEY)
        .single_line()
        .label(lmdv_i18n::t!("cm.gotoLine"))
        .w(110.0)
        .on_edit(|state: &mut WindowState| state.active_goto_edit())
        .on_input_key(|state: &mut WindowState, event, tx| state.goto_key(event, tx))
        .on_submit(|state: &mut WindowState, tx: &mut Tx| state.submit_goto_line(tx));
    let mut row = row()
        .key("goto-line-bar")
        .w_full()
        .fill(c.layer_01)
        .px(10.0)
        .py(4.0)
        .gap(6.0)
        .center_y()
        .child(text(lmdv_i18n::t!("cm.gotoLine")).font(kit.ty.small_medium).color(c.text_muted))
        .child(field)
        .child(
            rune_kit::Button::new(lmdv_i18n::t!("cm.go"))
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .on_press(|state: &mut WindowState, tx: &mut Tx| state.submit_goto_line(tx))
                .build(kit)
                .key("goto-line-go"),
        )
        .child(
            rune_kit::Button::new(lmdv_i18n::t!("cm.close"))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|state: &mut WindowState| state.cancel_goto_line())
                .build(kit)
                .key("goto-line-cancel"),
        );
    if let Some(error) = &goto.error {
        row = row.child(text(error.clone()).key("goto-line-error").font(kit.ty.small).color(c.danger.fg).truncate());
    }
    row
}

/// The filtered `/` block menu (E-28).
fn slash_menu_view(kit: &Kit, menu: &SlashMenu) -> El {
    let c = &kit.c;
    let items = crate::edit_ui::slash_items(&menu.query);
    let mut list = col()
        .key("slash-menu")
        .w_full()
        .mx(10.0)
        .mb(4.0)
        .padding(4.0)
        .gap(1.0)
        .radius(kit.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_muted)
        .role("menu")
        .label(lmdv_i18n::t!("cm.completions"));
    for (index, item) in items.iter().enumerate() {
        let selected = index == menu.selected;
        let label = item.label.clone();
        let visible = label.clone();
        list = list.child(
            rune_kit::Button::new(label.clone())
                .variant(if selected { ButtonVariant::Contrast } else { ButtonVariant::Ghost })
                .control_size(ControlSize::Small)
                .expanded(selected)
                .help(label)
                .label_with(move |font, ink| text(visible.clone()).font(font).color(ink))
                .on_press(move |state: &mut WindowState, tx: &mut Tx| state.pick_slash_item(index, tx))
                .build(kit)
                .w_full()
                .role("menuitem")
                .key(format!("slash-item-{index}")),
        );
    }
    list
}

/// The bounded wiki-link completion list (OI-248). The popup reuses the `/`
/// menu's anchored panel pattern and keeps arrows, Enter and Escape for its
/// own highlight while open.
fn wiki_menu_view(kit: &Kit, menu: &WikiMenu) -> El {
    let c = &kit.c;
    let mut list = col()
        .key("wiki-menu")
        .w_full()
        .mx(10.0)
        .mb(4.0)
        .padding(4.0)
        .gap(1.0)
        .radius(kit.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_muted)
        .role("menu")
        .label(lmdv_i18n::t!("wiki.menuLabel"));
    for (index, item) in menu.items.iter().enumerate() {
        let selected = index == menu.selected;
        let label = format!("[[{}]]", item.name);
        let detail = if item.detail.is_empty() { label.clone() } else { format!("{label} · {}", item.detail) };
        let visible = format!("[[{}]]", item.name);
        list = list.child(
            rune_kit::Button::new(label.clone())
                .variant(if selected { ButtonVariant::Contrast } else { ButtonVariant::Ghost })
                .control_size(ControlSize::Small)
                .expanded(selected)
                .help(detail)
                .label_with(move |font, ink| text(visible.clone()).font(font).color(ink))
                .on_press(move |state: &mut WindowState, tx: &mut Tx| state.pick_wiki_item(index, tx))
                .build(kit)
                .w_full()
                .role("menuitem")
                .key(format!("wiki-item-{index}")),
        );
    }
    list
}

/// The Save / Discard / conflict / draft dialogs (E-10/E-13/E-17).
fn editor_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(prompt) = state.prompt() else { return };
    let title = prompt.title();
    let body = match prompt {
        crate::editor::Prompt::DiscardEdit { .. } => lmdv_i18n::t!("msg.discardQ").to_owned(),
        crate::editor::Prompt::CloseTab { tab, .. } => {
            let name = state.tab(*tab).map(Tab::full_title).unwrap_or_else(|| "lmdv".to_owned());
            lmdv_i18n::t!("prompt.closeTabBody", "name" => name)
        }
        crate::editor::Prompt::CloseWindow => state.close_window_question(),
        crate::editor::Prompt::Quit => {
            let names = state.quit_document_names();
            lmdv_i18n::t!("prompt.quitBody", "names" => lmdv_i18n::list(&names))
        }
        crate::editor::Prompt::SaveConflict { .. } => lmdv_i18n::t!("prompt.saveConflictBody").to_owned(),
        crate::editor::Prompt::TaskConflict { .. } => lmdv_i18n::t!("prompt.taskConflictBody").to_owned(),
        crate::editor::Prompt::FileDeleted { .. } => lmdv_i18n::t!("prompt.deletedBody").to_owned(),
        crate::editor::Prompt::DiskChanged { .. } => lmdv_i18n::t!("prompt.diskChangedBody").to_owned(),
        crate::editor::Prompt::Draft { draft, .. } => lmdv_i18n::t!("prompt.draftBody", "at" => draft.at.clone()),
        crate::editor::Prompt::LeaseHeld { holder } => {
            lmdv_i18n::t!("prompt.leaseBody", "n" => holder.window.0)
        }
        // OI-051: L-07's honest "not a Markdown document" question, now as a
        // modal. The full path is shown so the hand-off is explicit.
        crate::editor::Prompt::OpenExternal { path } => {
            crate::links::external_open_question(&path.display().to_string())
        }
        // ADR-029: the only automatic network result, shown as a read-only
        // question. The version comes from the release tag, never from a file.
        crate::editor::Prompt::UpdateAvailable { version, .. } => {
            lmdv_i18n::t!("prompt.updateBody", "version" => version.clone())
        }
    };
    let mut actions = row().key("prompt-actions").w_full().gap(8.0).justify_end();
    match prompt {
        crate::editor::Prompt::DiscardEdit { .. } => {
            // E-13: leaving edit mode asks Discard / Cancel, not Save.
            actions = actions.child(
                Button::new(lmdv_i18n::t!("msg.discard"))
                    .variant(ButtonVariant::Outline)
                    .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_discard_edit(tx))
                    .build(kit)
                    .key("prompt-primary"),
            );
        }
        crate::editor::Prompt::CloseTab { .. } => {
            actions = actions
                .child(
                    Button::new(lmdv_i18n::t!("msg.save"))
                        .variant(ButtonVariant::Contrast)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                        .build(kit)
                        .key("prompt-primary"),
                )
                .child(
                    Button::new(lmdv_i18n::t!("msg.dontSave"))
                        .variant(ButtonVariant::Outline)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_secondary(tx))
                        .build(kit)
                        .key("prompt-secondary"),
                );
        }
        crate::editor::Prompt::CloseWindow | crate::editor::Prompt::Quit => {
            actions = actions
                .child(
                    Button::new(lmdv_i18n::t!("msg.saveAll"))
                        .variant(ButtonVariant::Contrast)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                        .build(kit)
                        .key("prompt-primary"),
                )
                .child(
                    Button::new(lmdv_i18n::t!("msg.dontSave"))
                        .variant(ButtonVariant::Outline)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_secondary(tx))
                        .build(kit)
                        .key("prompt-secondary"),
                );
        }
        crate::editor::Prompt::SaveConflict { .. } => {
            actions = actions
                .child(
                    Button::new(lmdv_i18n::t!("msg.overwrite"))
                        .variant(ButtonVariant::Danger)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                        .build(kit)
                        .key("prompt-primary"),
                )
                .child(
                    Button::new(lmdv_i18n::t!("msg.keepTheirs"))
                        .variant(ButtonVariant::Outline)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_secondary(tx))
                        .build(kit)
                        .key("prompt-secondary"),
                );
        }
        crate::editor::Prompt::TaskConflict { .. } => {
            actions = actions
                .child(
                    Button::new(lmdv_i18n::t!("msg.overwrite"))
                        .variant(ButtonVariant::Danger)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                        .build(kit)
                        .key("prompt-primary"),
                )
                .child(
                    Button::new(lmdv_i18n::t!("msg.keepTheirs"))
                        .variant(ButtonVariant::Outline)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_secondary(tx))
                        .build(kit)
                        .key("prompt-secondary"),
                );
        }
        crate::editor::Prompt::FileDeleted { .. } => {
            actions = actions.child(
                Button::new(lmdv_i18n::t!("msg.saveAgain"))
                    .variant(ButtonVariant::Contrast)
                    .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                    .build(kit)
                    .key("prompt-primary"),
            );
        }
        crate::editor::Prompt::DiskChanged { .. } => {
            actions = actions
                .child(
                    Button::new(lmdv_i18n::t!("msg.reload"))
                        .variant(ButtonVariant::Danger)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                        .build(kit)
                        .key("prompt-primary"),
                )
                .child(
                    Button::new(lmdv_i18n::t!("prompt.keepMine"))
                        .variant(ButtonVariant::Outline)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_secondary(tx))
                        .build(kit)
                        .key("prompt-secondary"),
                );
        }
        crate::editor::Prompt::Draft { .. } => {
            actions = actions
                .child(
                    Button::new(lmdv_i18n::t!("msg.restore"))
                        .variant(ButtonVariant::Contrast)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                        .build(kit)
                        .key("prompt-primary"),
                )
                .child(
                    Button::new(lmdv_i18n::t!("msg.discard"))
                        .variant(ButtonVariant::Outline)
                        .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_secondary(tx))
                        .build(kit)
                        .key("prompt-secondary"),
                );
        }
        crate::editor::Prompt::LeaseHeld { .. } => {
            actions = actions.child(
                Button::new(lmdv_i18n::t!("prompt.ok"))
                    .variant(ButtonVariant::Contrast)
                    .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                    .build(kit)
                    .key("prompt-primary"),
            );
        }
        crate::editor::Prompt::OpenExternal { .. } => {
            // The only hand-off is this explicit Open; Cancel, Escape and the
            // backdrop all run `prompt_cancel` and leave the file untouched.
            actions = actions.child(
                Button::new(lmdv_i18n::t!("msg.openFile"))
                    .variant(ButtonVariant::Contrast)
                    .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                    .build(kit)
                    .key("prompt-primary"),
            );
        }
        crate::editor::Prompt::UpdateAvailable { .. } => {
            // No auto-open: the page is reached only through this button.
            actions = actions.child(
                Button::new(lmdv_i18n::t!("prompt.updateOpen"))
                    .variant(ButtonVariant::Contrast)
                    .on_press(|state: &mut WindowState, tx: &mut Tx| state.prompt_primary(tx))
                    .build(kit)
                    .key("prompt-primary"),
            );
        }
    }
    actions = actions.child(
        Button::new(lmdv_i18n::t!("msg.cancel"))
            .variant(ButtonVariant::Ghost)
            .on_press(|state: &mut WindowState| state.prompt_cancel())
            .build(kit)
            .key("prompt-cancel"),
    );
    Dialog::new("editor", title)
        .open(true)
        .description(body)
        .fit()
        .on_close(|state: &mut WindowState| state.prompt_cancel())
        .child(
            col()
                .key("prompt-body")
                .w_full()
                .child(actions)
                .child(text(lmdv_i18n::t!("editor.escapeCancels")).font(kit.ty.small).color(c.text_faint)),
        )
        .build(kit, layer);
}

/// The reading article with the section line and progress hairline over it;
/// the floating find bar lives in the pane's top-centre stack (H-06/R-16–R-19).
///
/// The stacks are out of flow at the top of the pane, so the article keeps the
/// full viewport; while the find bar shows, the reader's scroll margin reserves
/// its band so `Tx::scroll_into_view` lands a match below it (R-19).
fn reader_pane(
    doc: &lmdv_core::Document,
    model: &std::sync::Arc<lmdv_md::MdDoc>,
    tab: &Tab,
    state: &WindowState,
    cx: &mut Cx<WindowState>,
    kit: &Kit,
) -> El {
    let article = reader_article(doc, model, tab, state, cx, kit);
    // O-07–O-10/R-03: the line and hairline float over the scrolling article and
    // take no layout, so the text passes under them without moving. They belong
    // to the reading view; the editor's preview never shows them.
    let viewer = tab.view.mode == Mode::Viewer;
    let reader_width = cx.layout_size(reader::ARTICLE_SCROLL_KEY).map_or(reader::READER_MAX_WIDTH, |size| size[0]);
    let strip_height = cx.layout_size(reader::ARTICLE_SCROLL_KEY).map_or(0.0, |size| size[1]);
    let line = if viewer { state.section_line_overlay(kit, reader_width) } else { None };
    let progress = if viewer { state.progress_overlay(kit) } else { None };
    let shield = if viewer { state.section_swallow_shield(state.ui.last_now) } else { None };
    let mut pane = col().key("reader-pane").w_full().h_full().min_h(0.0).child(article);
    if let Some(line) = line {
        pane = pane.child(line);
    }
    if let Some(progress) = progress {
        pane = pane.child(progress);
    }
    if let Some(shield) = shield {
        pane = pane.child(shield);
    }
    // OI-203: publish this frame's ticks in strip pixels, then draw the
    // strip over the article's right margin. Find hits are appended here —
    // not in the pure model — so the ticks follow the reader's own find bar.
    if viewer {
        let mut marks = crate::minimap::marks(model, strip_height);
        if tab.view.reader_find.open {
            let lines = model.line_count().max(1) as f32;
            for range in &tab.view.reader_find.matches {
                let y = ((model.line_of(range.start) as f32 / lines) * strip_height).clamp(0.0, strip_height);
                marks.push(MinimapMark { kind: MinimapKind::Find, block_key: String::new(), y, source: range.clone() });
            }
        }
        marks
            .sort_by(|left, right| left.y.total_cmp(&right.y).then_with(|| left.source.start.cmp(&right.source.start)));
        state.minimap_height.set(strip_height);
        *state.minimap_marks.borrow_mut() = marks;
        pane = pane.child(minimap_strip(state, kit));
    } else {
        state.minimap_height.set(0.0);
        state.minimap_marks.borrow_mut().clear();
    }
    pane
}

/// OI-203: the article's structure strip. It is a narrow, out-of-flow layer
/// in the empty scrollbar margin: it takes a press/drag to scrub but never
/// covers the text band, so selection and links keep their own gestures.
fn minimap_strip(state: &WindowState, kit: &Kit) -> El {
    let c = &kit.c;
    let mut strip = el()
        .key(MINIMAP_KEY)
        .pin(None, Some(0.0), Some(0.0), Some(0.0))
        .w(MINIMAP_WIDTH)
        .h_full()
        .a11y_hidden()
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            if let Some(point) = tx.press_point() {
                state.minimap_jump(point.y);
            }
        })
        .on_drag(|state: &mut WindowState, drag: &mut rune::Drag, _: &mut Tx| state.minimap_jump(drag.y));
    let marks = state.minimap_marks.borrow();
    for (index, mark) in marks.iter().enumerate() {
        let color = match mark.kind {
            MinimapKind::Heading(_) => c.bg_accent,
            MinimapKind::Task => c.success.fg,
            MinimapKind::Table => c.border_focus,
            MinimapKind::Code => c.text_muted,
            MinimapKind::Find => c.warning.icon,
        };
        strip = strip.child(
            el().key(format!("{MINIMAP_TICK_PREFIX}{index}"))
                .absolute(1.0, mark.y)
                .w(MINIMAP_TICK_W)
                .h(MINIMAP_TICK_H)
                .radius(1.0)
                .fill(color),
        );
    }
    strip
}

/// The floating reading find bar: query, `current/total`, previous, next and
/// close (R-16/R-18).
fn reader_find_bar(tab: &Tab, kit: &Kit) -> El {
    let c = &kit.c;
    let find = &tab.view.reader_find;
    let query = text_input(&find.query, kit.ty.ui)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key(READER_FIND_QUERY_KEY)
        .single_line()
        .label(lmdv_i18n::t!("cm.find"))
        .placeholder(lmdv_i18n::t!("find.placeholder"), c.text_faint)
        .w(220.0)
        .on_edit(|state: &mut WindowState| state.active_reader_find_edit())
        .on_input_change(|state: &mut WindowState, tx| state.reader_find_changed(tx))
        .on_input_key(|state: &mut WindowState, event, tx| state.reader_find_key(event, tx));
    let count: El = if let Some(error) = find.error.as_ref() {
        row()
            .key("reader-find-count")
            .min_w(38.0)
            .child(text(error.clone()).key("reader-find-error").font(kit.ty.small).color(c.danger.fg).truncate())
    } else {
        text(find.counter())
            .key("reader-find-count")
            .font(kit.ty.small)
            .color(if find.matches.is_empty() { c.text_faint } else { c.text_muted })
            .min_w(38.0)
    };
    let case = find_toggle_button(
        "reader-find-case",
        "Aa",
        lmdv_i18n::t!("cm.matchCase"),
        find.case_sensitive,
        kit,
        |state, tx| {
            state.toggle_reader_find_case(tx);
        },
    );
    let whole = find_toggle_button(
        "reader-find-whole-word",
        "W",
        lmdv_i18n::t!("cm.byWord"),
        find.whole_word,
        kit,
        |state, tx| {
            state.toggle_reader_find_whole_word(tx);
        },
    );
    let regex =
        find_toggle_button("reader-find-regex", ".*", lmdv_i18n::t!("cm.regexp"), find.regex, kit, |state, tx| {
            state.toggle_reader_find_regex(tx);
        });
    let previous = find_option_button(
        "↑",
        lmdv_i18n::t!("find.prev"),
        "Shift+Enter",
        "reader-find-prev",
        false,
        kit,
        |state, tx| {
            state.reader_find_prev(tx);
        },
    );
    let next =
        find_option_button("↓", lmdv_i18n::t!("find.next"), "Enter", "reader-find-next", false, kit, |state, tx| {
            state.reader_find_next(tx);
        });
    let close = IconButton::new(kit.glyph.close)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label(lmdv_i18n::t!("find.close"))
        .help(lmdv_i18n::t!("find.close"))
        .on_press(|state: &mut WindowState, tx: &mut Tx| {
            state.close_reader_find(tx);
        })
        .build(kit)
        .key("reader-find-close");
    row()
        .key("reader-find-bar")
        .px(10.0)
        .py(6.0)
        .gap(6.0)
        .center_y()
        .radius(kit.radius.md)
        .fill(c.layer_01)
        .border(1.0, c.border_base)
        .shadow(4.0, 16.0, rune::Color { r: 0.0, g: 0.0, b: 0.0, a: 0.22 })
        .role("search")
        .label(lmdv_i18n::t!("cm.find"))
        .child(query)
        .child(count)
        .child(previous)
        .child(next)
        .child(case)
        .child(whole)
        .child(regex)
        .child(close)
}

fn reader_article(
    doc: &lmdv_core::Document,
    model: &std::sync::Arc<lmdv_md::MdDoc>,
    tab: &Tab,
    state: &WindowState,
    cx: &mut Cx<WindowState>,
    kit: &Kit,
) -> El {
    let look = state.current_appearance(cx.system_dark());
    // E-06: a diagram is reused by its source while the theme is unchanged; a
    // theme switch drops every cached card before this frame builds.
    state.editor.mermaid.set_theme(look.theme.fingerprint());
    let width = cx.layout_size(reader::ARTICLE_SCROLL_KEY).map_or(reader::READER_MAX_WIDTH, |size| size[0]);
    let column_width = crate::settings::column_max_width(state.shared().prefs().reader.width);
    let scale = cx.env().scale;
    let root = state.document_root(doc);
    let image_size = width.min(look.theme.image_max_width);
    let math = WindowMath::new(&state.math, look.theme.text, scale);
    let images = WindowImages::new(
        state.image_cell(),
        state.window_waker(),
        state.shared().is_headless(),
        root,
        image_size,
        scale,
    );

    let anchor = reader::viewport_anchor(cx, model, state.scroll_snapshot());
    state.set_viewport_anchor(anchor);
    // O-12: the drawn headings' tops, from this frame's layout, so a heading
    // jump can tell whether it would move the page at all. The editor's preview
    // is not a reading surface, so it publishes none.
    let headings = if tab.view.mode == Mode::Viewer {
        let headings = crate::section::measure_headings(cx, model);
        state.set_heading_tops(headings.clone());
        // OI-162: the footnote entries and their first references, so a `fn:`/
        // `fnref:` jump can glide when its target is already on screen.
        state.set_footnote_tops(crate::reading::measure_footnotes(cx, model));
        headings
    } else {
        state.set_heading_tops(Vec::new());
        state.set_footnote_tops(Vec::new());
        Vec::new()
    };
    if tab.view.mode == Mode::Editor {
        // E-07: measure the preview blocks around the editor's top and caret
        // once per frame. `Cx::layout` is unscrolled layout, so scrolling the
        // preview does not re-run this view through these reads.
        state.publish_preview_geometry(model, cx);
    } else {
        // O-07–O-10: this frame's heading path, once the page has settled. The
        // reads also make the view follow a scroll, as the anchor above does.
        crate::section::compute(state, cx, model, &headings);
        // OI-098: the top-level block under the viewport's top, for the
        // keyboard's “Edit from here”.
        state.reading.reader_block.set(crate::reader::reading_block(cx, model, state.scroll_snapshot()));
        // R-19: the fallback scroll band and the current hit's inner
        // horizontal scroller, for the painted-box reveal's exact centre.
        crate::reader_find::publish_band(cx, model, tab);
        crate::reader_find::publish_find_scroll(cx, model, tab);
    }
    let find_margin = if tab.view.mode == Mode::Viewer && tab.view.reader_find.open {
        READER_FIND_BAND + if state.section_line.visible() { crate::section::SECTION_LINE_HEIGHT } else { 0.0 }
    } else {
        0.0
    };
    // D-06/R-28: the empty margin is outside the column's text band, so the
    // primary button's press is checked against this frame's column and its
    // padding. The viewport's rect starts the autoscroll's edge bands.
    state.reader_pan.record_geometry(
        cx.layout(reader::ARTICLE_SCROLL_KEY),
        cx.layout(reader::ARTICLE_KEY),
        cx.layout(lmdv_render::DOC_KEY),
        reader::column_padding(width).0,
    );

    // L-MEDIA: the reader gets the document's persistent player cache in viewer
    // mode; the editor preview and headless scenes keep the placeholder.
    let no_media = lmdv_render::NoMedia;
    let media: &dyn lmdv_render::MediaResolver =
        match (tab.view.mode == Mode::Viewer).then_some(tab.view.media.as_ref()).flatten() {
            Some(cache) => {
                cache.set_waker(state.window_waker());
                &**cache
            }
            None => &no_media,
        };

    reader::ReaderView::new(model, &look.theme, &look.style, state.scroll_cell())
        .focus_regions(if tab.view.mode == Mode::Viewer { state.focus_dim_regions() } else { Vec::new() })
        .width(width)
        .max_width(column_width)
        .memo(article_state_version(state, tab))
        .scroll_signal(state.scroll_signal_cell())
        .article_cursor(state.reader_pan.cursor())
        .math(&math)
        .images(&images)
        .media(media)
        .mermaid(state.mermaid_cache())
        .wires(RenderWires {
            // OI-195: the reader's links carry their context menu; the editor
            // preview keeps its block menu on a secondary press (E-04).
            link: Some(if tab.view.mode == Mode::Viewer { state.link_wire() } else { state.preview_link_wire() }),
            // M-07: task boxes are live only in the reading view. The editor's
            // preview and source keep every task click read-only. The wire goes
            // on the real checkbox control, not its row (OI-091).
            task: None,
            task_control: (tab.view.mode == Mode::Viewer).then(|| state.task_control_wire()),
            // E-35/E-04: a block maps a preview double-click or right-click to
            // its source line in both modes (the double-click acts only while
            // editing).
            // OI-213: compose the note's margin mark with the existing block
            // handlers; with no sidecar notes the tree is unchanged.
            block: Some(state.annotation_block_wire(state.cached_block_wire().clone(), kit)),
            // M-06/X-16: every table gets the hover action bar, copy and preview.
            table: Some(state.table_wire(kit)),
            // V-01: every drawn image and diagram opens the full-window preview.
            // The editor's preview keeps its own click (E-35), as task boxes do.
            media: (tab.view.mode == Mode::Viewer).then(|| state.media_wire(kit)),
            // L-12: a viewer's `<area>` hit boxes open their destination; the
            // editor's preview keeps its own clicks, as task boxes do.
            area: (tab.view.mode == Mode::Viewer).then(|| state.area_wire()),
        })
        .details(Some(&tab.view as &dyn DetailsState))
        .scale(scale)
        .background(kit.c.bg_base)
        // R-19/OI-084: paint the find hits and the `--line` flash, and keep the
        // floating bar's band clear when revealing a match.
        .highlights(state.reader_highlights(tab))
        .scroll_margin(find_margin)
        .build()
}

/// The app state a reused article must still be built again for.
///
/// [`reader::ReaderView::memo`] keeps the drawer, but a handler reads the tab
/// it belongs to, the open `<details>` cards are drawn from the tab, and the
/// table bar's copy check is read while building. Scrolling changes none of
/// them, which is what makes the article reusable frame after frame.
fn article_state_version(state: &WindowState, tab: &Tab) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    tab.id.hash(&mut hasher);
    (tab.view.mode == Mode::Editor).hash(&mut hasher);
    tab.view.details_open.hash(&mut hasher);
    if let Some((key, _)) = state.tables.flash.borrow().as_ref() {
        key.hash(&mut hasher);
    }
    hasher.finish()
}

/// A deleted backing file: the buffer survives and Save again recreates it.
fn gone_card(doc: &Document, kit: &Kit) -> El {
    let c = &kit.c;
    let actions = row()
        .key("gone-actions")
        .gap(8.0)
        .child(
            Button::new(lmdv_i18n::t!("msg.saveAgain"))
                .variant(ButtonVariant::Contrast)
                .on_press(|state: &mut WindowState| state.request_save_again())
                .build(kit)
                .key("save-again"),
        )
        .child(
            Button::new(lmdv_i18n::t!("tab.closeTab"))
                .variant(ButtonVariant::Ghost)
                .on_press(|state: &mut WindowState| state.close_active_tab())
                .build(kit)
                .key("close-gone-tab"),
        );
    col()
        .key("document-gone")
        .w_full()
        .h_full()
        .center()
        .gap(10.0)
        .child(text(doc.title.borrow().clone()).font(TextStyle::new(18.0, 600.0)).color(c.text_base))
        .child(text(lmdv_i18n::t!("msg.deletedDetail")).font(kit.ty.small).color(c.text_muted))
        .child(actions)
}

fn status_card(kit: &Kit, title: &str, detail: &str, action: Option<El>) -> El {
    let c = &kit.c;
    let mut card = col()
        .key("document-status")
        .w_full()
        .h_full()
        .center()
        .gap(8.0)
        .child(text(title.to_owned()).font(kit.ty.ui_medium).color(c.text_base))
        .child(text(detail.to_owned()).font(kit.ty.small).color(c.text_muted));
    if let Some(action) = action {
        card = card.child(action);
    }
    card
}

fn error_card(doc: &Document, message: &str, kit: &Kit) -> El {
    let c = &kit.c;
    let path = doc.key.borrow().path().map(|path| path.to_path_buf());
    let mut actions = row().key("error-actions").gap(8.0);
    if let Some(path) = path {
        actions = actions.child(
            Button::new(lmdv_i18n::t!("msg.tryAgain"))
                .variant(ButtonVariant::Outline)
                .on_press(move |state: &mut WindowState, tx: &mut Tx| {
                    state.open_path(path.clone());
                    state.apply_pending_scroll(tx);
                })
                .build(kit)
                .key("retry-open"),
        );
    }
    actions = actions.child(
        Button::new(lmdv_i18n::t!("tab.closeTab"))
            .variant(ButtonVariant::Ghost)
            .on_press(|state: &mut WindowState| state.close_active_tab())
            .build(kit)
            .key("close-error-tab"),
    );

    col()
        .key("document-error")
        .w_full()
        .h_full()
        .center()
        .gap(10.0)
        .child(text(doc.title.borrow().clone()).font(TextStyle::new(18.0, 600.0)).color(c.text_base))
        .child(text(lmdv_i18n::t!("msg.openFailedCard")).font(kit.ty.body).color(c.text_muted))
        .child(text(message.to_owned()).font(kit.ty.small).color(c.danger.fg).wrap())
        .child(actions)
}

fn source_preview(doc: &Document, kit: &Kit, note: Option<&str>) -> El {
    let c = &kit.c;
    let buffer = doc.text();
    let total = buffer.line_count();
    let line_limit = total.min(PREVIEW_MAX_LINES);
    let mut drawn = 0usize;
    let mut bytes = 0usize;
    let mut lines = col().key("document-lines").w_full().gap(0.0);

    for line in 0..line_limit {
        let range = buffer.line_range(line);
        let raw = &buffer.text()[range];
        if drawn > 0 && bytes + raw.len() > PREVIEW_MAX_BYTES {
            break;
        }
        bytes += raw.len();
        drawn += 1;
        let display = raw.strip_suffix('\n').unwrap_or(raw);
        let body = if display.is_empty() { " ".to_owned() } else { display.to_owned() };
        lines = lines.child(
            row()
                .key(format!("line-{line}"))
                .w_full()
                .items_start()
                .gap(14.0)
                .child(
                    text((line + 1).to_string())
                        .font(kit.ty.mono)
                        .color(c.text_faint)
                        .w(44.0)
                        .align(Align::End)
                        .a11y_hidden(),
                )
                .child(text(body).font(kit.ty.mono).color(c.text_base).wrap().grow(1.0)),
        );
    }

    let mut footer = col().key("document-footer").w_full().px(24.0).pt(8.0).pb(16.0).gap(4.0);
    if let Some(note) = note {
        footer = footer.child(text(note.to_owned()).key("document-note").font(kit.ty.small).color(c.danger.fg).wrap());
    }
    if drawn < total {
        footer = footer.child(
            text(lmdv_i18n::t!("msg.sourcePreviewTruncated", "drawn" => drawn, "total" => total))
                .font(kit.ty.small)
                .color(c.text_faint),
        );
    }

    col()
        .key("document")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(
            row()
                .key("document-header")
                .w_full()
                .px(24.0)
                .py(12.0)
                .gap(12.0)
                .center_y()
                .child(
                    text(doc.title.borrow().clone())
                        .key("document-title")
                        .font(kit.ty.ui_medium)
                        .color(c.text_base)
                        .truncate()
                        .grow(1.0),
                )
                .child(
                    text(lmdv_i18n::t!("msg.sourcePreview", "n" => total))
                        .font(kit.ty.small)
                        .color(c.text_muted)
                        .shrink(),
                ),
        )
        .child(el().key("document-separator").w_full().h(1.0).fill(c.border_muted))
        .child(
            col()
                .key("document-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(col().w_full().px(24.0).py(12.0).child(lines))
                .child(footer),
        )
}

/// The “Drop to open” card a file drag shows over the window (D-01/H-12).
///
/// It is decoration for a gesture already in flight: it takes no pointer
/// events, no keyboard focus and no accessibility node, so the drag can end on
/// anything under it and a reader never hears it. The hover comes from the
/// root's `on_drop_hover` and ends when the drag leaves or drops.
fn drop_overlay(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    if !state.drop.over() {
        return;
    }
    let c = &kit.c;
    let card = row()
        .key(DROP_CARD_KEY)
        .padding(16.0)
        .gap(10.0)
        .center_y()
        .focusable(false)
        .a11y_hidden()
        .child(icon(&icons::DOCUMENT, 20.0).color(c.icon_muted))
        .child(text(lmdv_i18n::t!("drop.card")).font(kit.ty.ui_medium).color(c.text_base));
    let surface = rune_kit::popover::raised(kit, card, kit.radius.md);
    layer.push(
        el().key(DROP_OVERLAY_KEY)
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .focusable(false)
            .a11y_hidden()
            .center()
            .child(surface),
    );
}

/// The notice card at the top centre of the pane (H-06/H-07/A-10).
///
/// One message at a time, with its kind's icon and colour, an optional action
/// and the dismiss ×. The message is the live region: non-errors are a polite
/// `status`, errors an assertive `alert`. Rune announces a live region when its
/// text changes, so a notice numbers itself (`Notice::seq`) and a repeat gets an
/// alternating zero-width mark — the clear-before-write rule, spelled the same
/// way Rune's own `Tx::announce` spells it, without blanking the bar for a
/// frame. The action and dismiss labels sit outside the region, so a reader
/// hears the message alone.
///
/// It floats over the article (a card, not a full-width strip), so the reading
/// flow never shifts when a message appears; [`pane_top_overlay`] stacks it
/// with the reader's find bar so the two never overlap.
fn notice_bar(notice: &Notice, kit: &Kit) -> El {
    let c = &kit.c;
    let (state, glyph) = match notice.kind {
        NoticeKind::Info => (c.info, &icons::INFO),
        NoticeKind::Success => (c.success, &icons::CHECK),
        NoticeKind::Warning => (c.warning, &icons::WARNING),
        NoticeKind::Error => (c.danger, &icons::ERROR),
    };
    let spoken = if notice.seq.is_multiple_of(2) { format!("{}\u{200B}", notice.text) } else { notice.text.clone() };
    let mut bar = row()
        .key("notice")
        .px(12.0)
        .py(7.0)
        .gap(10.0)
        .center_y()
        .max_w(620.0)
        .w_frac(0.9)
        .radius(kit.radius.md)
        .fill(state.bg)
        .border(1.0, state.border)
        .shadow(4.0, 16.0, rune::Color { r: 0.0, g: 0.0, b: 0.0, a: 0.22 })
        .child(icon(glyph, 14.0).color(state.icon).key("notice-icon").a11y_hidden())
        .child(
            text(spoken)
                .key("notice-text")
                .role(if notice.kind.is_error() { "alert" } else { "status" })
                .live_region(if notice.kind.is_error() { LiveRegion::Assertive } else { LiveRegion::Polite })
                .font(kit.ty.small)
                .color(c.text_base)
                .wrap()
                .grow(1.0),
        );
    if let Some(action) = &notice.action {
        bar = bar.child(
            Button::new(action.label())
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|state: &mut WindowState| state.run_notice_action())
                .build(kit)
                .key("notice-action"),
        );
    }
    bar.child(
        IconButton::new(kit.glyph.close)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .label(lmdv_i18n::t!("notice.dismiss"))
            .on_press(|state: &mut WindowState| state.dismiss_notice())
            .build(kit)
            .key("dismiss-notice"),
    )
}

/// OI-202: the workspace task inbox. A compact modal over the article; a
/// row's box toggles through the reader's own task write (same file save and
/// Undo), and its label focuses the owning tab and source line.
fn task_inbox_dialog(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(items) = state.ui.task_inbox.as_ref() else { return };
    let mut rows = col().key("task-inbox-rows").w_full().gap(2.0);
    if items.is_empty() {
        rows = rows.child(
            text(lmdv_i18n::t!("task.inboxEmpty"))
                .key("task-inbox-empty")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full()
                .align(Align::Center),
        );
    }
    for (index, item) in items.iter().enumerate() {
        let mut line = row()
            .key(format!("task-inbox-row-{index}"))
            .w_full()
            .gap(8.0)
            .center_y()
            .px(8.0)
            .py(5.0)
            .radius(kit.radius.md)
            .fill(c.layer_01)
            .border(1.0, c.border_muted);
        let toggle = index;
        line = line.child(
            el().key(format!("task-inbox-toggle-{index}"))
                .role("button")
                .label(format!("[{}] {}", if item.checked { "x" } else { " " }, item.text))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.toggle_task_inbox_item(toggle))
                .child(text(if item.checked { "☑" } else { "☐" }).font(kit.ty.ui).color(if item.checked {
                    c.text_muted
                } else {
                    c.bg_accent
                })),
        );
        let focus = index;
        let mut name = row()
            .key(format!("task-inbox-label-{index}"))
            .role("button")
            .label(item.text.clone())
            .focusable(true)
            .cursor(Cursor::Pointer)
            .grow(1.0)
            .min_w(0.0)
            .on_press(move |state: &mut WindowState| state.focus_task_inbox_item(focus))
            .child(text(item.text.clone()).font(kit.ty.ui_medium).color(c.text_base).truncate().grow(1.0));
        if let Some(file) = item.path.file_name().and_then(|name| name.to_str()) {
            name = name.child(text(file.to_owned()).font(kit.ty.small).color(c.text_faint).shrink());
        }
        rows = rows.child(line.child(name));
    }
    let max_h = cx.layout_size("window-body").map_or(420.0, |[_, height]| (height - 180.0).clamp(160.0, 520.0));
    Dialog::new("task-inbox", lmdv_i18n::t!("cmd.taskInbox"))
        .open(state.ui.task_inbox.is_some())
        .width(560.0)
        .on_close(|state: &mut WindowState| state.close_task_inbox())
        .child(
            text(lmdv_i18n::t!("task.inboxHint"))
                .key("task-inbox-hint")
                .font(kit.ty.small)
                .color(c.text_muted)
                .w_full(),
        )
        .child(
            el().key("task-inbox-scroll")
                .w_full()
                .max_h(max_h)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
        .build(kit, layer);
}

/// OI-205: the “New from template” picker, one localized row per built-in
/// skeleton. Choosing a row makes an untitled document; nothing is written to
/// disk.
fn template_picker_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let mut rows = col().key("template-rows").w_full().gap(6.0);
    for (index, template) in crate::templates::BUILTIN.iter().enumerate() {
        let label = lmdv_i18n::text(lmdv_i18n::key(template.label_key)).to_owned();
        let id = template.id;
        rows = rows.child(
            row()
                .key(format!("template-row-{index}"))
                .w_full()
                .gap(10.0)
                .center_y()
                .px(12.0)
                .py(10.0)
                .radius(kit.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_muted)
                .role("button")
                .label(label.clone())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.new_from_template(id))
                .child(icon(&icons::DOCUMENT, 16.0).color(c.icon_muted))
                .child(text(label).font(kit.ty.ui_medium).color(c.text_base).grow(1.0)),
        );
    }
    Dialog::new("new-from-template", lmdv_i18n::t!("cmd.newFromTemplate"))
        .open(state.ui.template_picker)
        .width(420.0)
        .fit()
        .on_close(|state: &mut WindowState| state.close_template_picker())
        .child(rows)
        .build(kit, layer);
}

/// OI-207: the local backlinks panel. Each row names the linking document and
/// the destination as written; pressing one activates that tab at the source
/// line through the same path a task-inbox row uses.
fn backlinks_dialog(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(panel) = state.ui.backlinks.as_ref() else { return };
    let mut rows = col().key("backlinks-rows").w_full().gap(2.0);
    if panel.rows.is_empty() {
        rows = rows.child(
            text(lmdv_i18n::t!("backlinks.empty"))
                .key("backlinks-empty")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full()
                .align(Align::Center),
        );
    }
    for (index, link) in panel.rows.iter().enumerate() {
        let file = link
            .from_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| link.from_path.to_string_lossy().into_owned());
        let label = format!("{file}: {}", link.target);
        rows = rows.child(
            row()
                .key(format!("backlinks-row-{index}"))
                .w_full()
                .gap(8.0)
                .center_y()
                .px(8.0)
                .py(5.0)
                .radius(kit.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_muted)
                .role("button")
                .label(label.clone())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.focus_backlink(index))
                .child(text(file).font(kit.ty.ui_medium).color(c.text_base).truncate().shrink())
                .child(text(link.target.clone()).font(kit.ty.small).color(c.text_faint).truncate().grow(1.0)),
        );
    }
    let max_h = cx.layout_size("window-body").map_or(420.0, |[_, height]| (height - 180.0).clamp(160.0, 520.0));
    Dialog::new("backlinks", lmdv_i18n::t!("cmd.backlinks"))
        .open(true)
        .width(560.0)
        .on_close(|state: &mut WindowState| state.close_backlinks())
        .child(
            text(lmdv_i18n::t!("backlinks.hint")).key("backlinks-hint").font(kit.ty.small).color(c.text_muted).w_full(),
        )
        .child(
            el().key("backlinks-scroll")
                .w_full()
                .max_h(max_h)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
        .build(kit, layer);
}

/// OI-208: content search across the documents already parsed in this window.
/// The field's change handler refreshes hits; a repeated query over unchanged
/// model revisions reuses the cache instead of scanning again.
fn content_search_dialog(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(panel) = state.ui.content_search.as_ref() else { return };
    let field = text_input(&state.content_search_query, kit.ty.ui)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key("content-search-input")
        .single_line()
        .label(lmdv_i18n::t!("content.title"))
        .placeholder(lmdv_i18n::t!("content.placeholder"), c.text_faint)
        .w_full()
        .on_edit(|state: &mut WindowState| &mut state.content_search_query)
        .on_input_change(|state: &mut WindowState, _| state.content_search_query_changed())
        .on_input_key(|state: &mut WindowState, event, tx| state.content_search_key(event, tx));
    let count = lmdv_i18n::t!("content.results", "n" => panel.hits.len(), "total" => panel.total);
    let mut rows = col().key("content-search-rows").w_full().gap(2.0);
    if panel.hits.is_empty() {
        rows = rows.child(
            text(lmdv_i18n::t!("content.empty"))
                .key("content-search-empty")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full()
                .align(Align::Center),
        );
    }
    for (index, hit) in panel.hits.iter().enumerate() {
        // OI-220: an untitled/pasted hit has no file path. Show its tab's title
        // instead so the row still says which open document matched.
        let file = match hit.path_opt.as_deref() {
            Some(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
            None => {
                state.tabs().iter().find(|tab| tab.document_id() == Some(hit.doc)).map(Tab::title).unwrap_or_default()
            }
        };
        let label = format!("{file}:{} {}", hit.line, hit.snippet);
        rows = rows.child(
            row()
                .key(format!("content-search-hit-{index}"))
                .w_full()
                .gap(8.0)
                .center_y()
                .px(8.0)
                .py(5.0)
                .radius(kit.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_muted)
                .role("button")
                .label(label)
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.open_content_hit(index))
                .child(text(format!("{file}:{}", hit.line)).font(kit.ty.small).color(c.text_muted).shrink())
                .child(text(hit.snippet.clone()).font(kit.ty.ui).color(c.text_base).truncate().grow(1.0)),
        );
    }
    let max_h = cx.layout_size("window-body").map_or(420.0, |[_, height]| (height - 220.0).clamp(160.0, 520.0));
    Dialog::new("content-search", lmdv_i18n::t!("content.title"))
        .open(true)
        .width(640.0)
        .on_close(|state: &mut WindowState| state.close_content_search())
        .child(field)
        .child(text(count).key("content-search-count").font(kit.ty.small).color(c.text_muted).w_full())
        .child(
            el().key("content-search-scroll")
                .w_full()
                .max_h(max_h)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
        .build(kit, layer);
}

/// OI-212: the compare picker and the read-only side-by-side diff.
fn compare_dialog(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(panel) = state.ui.compare.as_ref() else { return };
    if !panel.diff_open {
        let docs = state.compare_documents();
        let mut rows = col().key("compare-rows").w_full().gap(2.0);
        for (index, doc) in docs.iter().enumerate() {
            let is_left = panel.left.as_ref().is_some_and(|entry| entry.doc == doc.doc);
            let is_right = panel.right.as_ref().is_some_and(|entry| entry.doc == doc.doc);
            let label =
                if doc.path.as_os_str().is_empty() { doc.title.clone() } else { doc.path.display().to_string() };
            let left = Button::new(lmdv_i18n::t!("compare.chooseLeft"))
                .variant(if is_left { ButtonVariant::Contrast } else { ButtonVariant::Outline })
                .control_size(ControlSize::Small)
                .on_press(move |state: &mut WindowState| state.compare_choose(index, false))
                .build(kit)
                .key(format!("compare-left-{index}"));
            let right = Button::new(lmdv_i18n::t!("compare.chooseRight"))
                .variant(if is_right { ButtonVariant::Contrast } else { ButtonVariant::Outline })
                .control_size(ControlSize::Small)
                .on_press(move |state: &mut WindowState| state.compare_choose(index, true))
                .build(kit)
                .key(format!("compare-right-{index}"));
            rows = rows.child(
                row()
                    .key(format!("compare-doc-{index}"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .px(8.0)
                    .py(5.0)
                    .radius(kit.radius.md)
                    .fill(c.layer_01)
                    .border(1.0, c.border_muted)
                    .child(text(label).font(kit.ty.ui).color(c.text_base).truncate().grow(1.0))
                    .child(left)
                    .child(right),
            );
        }
        let left = panel.left.as_ref().map(|entry| entry.title.clone()).unwrap_or_default();
        let right = panel.right.as_ref().map(|entry| entry.title.clone()).unwrap_or_default();
        let go = Button::new(lmdv_i18n::t!("compare.go"))
            .variant(ButtonVariant::Contrast)
            .disabled(panel.left.is_none() || panel.right.is_none())
            .on_press(|state: &mut WindowState| state.run_compare())
            .build(kit)
            .key("compare-go");
        let max_h = cx.layout_size("window-body").map_or(420.0, |[_, height]| (height - 200.0).clamp(160.0, 520.0));
        Dialog::new("compare-pick", lmdv_i18n::t!("compare.pick"))
            .open(true)
            .width(600.0)
            .on_close(|state: &mut WindowState| state.close_compare())
            .child(
                row()
                    .key("compare-selection")
                    .w_full()
                    .gap(10.0)
                    .child(
                        text(format!("{}: {left}", lmdv_i18n::t!("compare.left")))
                            .font(kit.ty.small)
                            .color(c.text_muted)
                            .truncate()
                            .grow(1.0),
                    )
                    .child(
                        text(format!("{}: {right}", lmdv_i18n::t!("compare.right")))
                            .font(kit.ty.small)
                            .color(c.text_muted)
                            .truncate()
                            .grow(1.0),
                    ),
            )
            .child(
                el().key("compare-pick-scroll")
                    .w_full()
                    .max_h(max_h)
                    .min_h(0.0)
                    .scroll(ScrollSpec { stick_bottom: false })
                    .child(rows),
            )
            .child(go)
            .build(kit, layer);
        return;
    }

    let title = lmdv_i18n::t!(
        "compare.title",
        "old" => panel.left.as_ref().map_or("", |entry| entry.title.as_str()),
        "new" => panel.right.as_ref().map_or("", |entry| entry.title.as_str()),
    );
    let mut grid = col().key("compare-grid").w_full().gap(0.0);
    for (index, diff) in panel.rows.iter().enumerate() {
        let left = diff.left_line.as_ref().map(|line| {
            let at = diff.left.unwrap_or(0);
            let removed = diff.right_line.is_none();
            row()
                .key(format!("compare-left-line-{index}"))
                .role("button")
                .label(format!("{}: {line}", lmdv_i18n::t!("ann.line", "n" => at + 1)))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.compare_source(true, at))
                .w_full()
                .px(6.0)
                .py(1.0)
                .fill(if removed { c.warning.bg.alpha(0.3) } else { c.bg_base })
                .child(
                    text(format!("{:>4}  {}", at + 1, line))
                        .font(kit.ty.small)
                        .color(if removed { c.warning.fg } else { c.text_base })
                        .w_full()
                        .truncate(),
                )
        });
        let right = diff.right_line.as_ref().map(|line| {
            let at = diff.right.unwrap_or(0);
            let added = diff.left_line.is_none();
            row()
                .key(format!("compare-right-line-{index}"))
                .role("button")
                .label(format!("{}: {line}", lmdv_i18n::t!("ann.line", "n" => at + 1)))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.compare_source(false, at))
                .w_full()
                .px(6.0)
                .py(1.0)
                .fill(if added { c.success.bg.alpha(0.3) } else { c.bg_base })
                .child(
                    text(format!("{:>4}  {}", at + 1, line))
                        .font(kit.ty.small)
                        .color(if added { c.success.fg } else { c.text_base })
                        .w_full()
                        .truncate(),
                )
        });
        grid = grid.child(
            row()
                .key(format!("compare-row-{index}"))
                .w_full()
                .gap(0.0)
                .child(el().w_full().grow(1.0).min_w(0.0).child(left.unwrap_or_else(|| el().w_full().h(1.0))))
                .child(el().w(1.0).fill(c.border_muted))
                .child(el().w_full().grow(1.0).min_w(0.0).child(right.unwrap_or_else(|| el().w_full().h(1.0)))),
        );
    }
    let max_h = cx.layout_size("window-body").map_or(520.0, |[_, height]| (height - 160.0).clamp(200.0, 620.0));
    let back = Button::new(lmdv_i18n::t!("compare.pick"))
        .variant(ButtonVariant::Outline)
        .on_press(|state: &mut WindowState| state.compare_back())
        .build(kit)
        .key("compare-back");
    let mut actions = row().key("compare-actions").w_full().gap(8.0).child(back);
    if panel.restore.is_some() {
        actions = actions.child(
            Button::new(lmdv_i18n::t!("snap.restore"))
                .variant(ButtonVariant::Contrast)
                .on_press(|state: &mut WindowState| state.restore_snapshot_version())
                .build(kit)
                .key("compare-restore"),
        );
    }
    Dialog::new("compare-diff", title)
        .open(true)
        .width(920.0)
        .on_close(|state: &mut WindowState| state.close_compare())
        .child(text(lmdv_i18n::t!("compare.hint")).key("compare-hint").font(kit.ty.small).color(c.text_muted).w_full())
        .child(
            el().key("compare-scroll")
                .w_full()
                .max_h(max_h)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(grid),
        )
        .child(actions)
        .build(kit, layer);
}

/// OI-223: the findings panel. Each row names the localized family and its
/// detail; pressing one closes the panel and reveals that source line.
fn diagnostics_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(panel) = state.ui.diagnostics.as_ref() else { return };
    let mut rows = col().key("diag-rows").w_full().gap(2.0);
    if panel.findings.is_empty() {
        rows = rows.child(
            text(lmdv_i18n::t!("diag.empty"))
                .key("diag-empty")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full()
                .align(Align::Center),
        );
    }
    for (index, finding) in panel.findings.iter().enumerate() {
        use crate::diagnostics::FindingKind;
        let label = match finding.kind {
            FindingKind::BrokenLink => lmdv_i18n::t!("diag.brokenLink"),
            FindingKind::DuplicateSlug => lmdv_i18n::t!("diag.duplicateSlug"),
            FindingKind::UndefinedFootnote => lmdv_i18n::t!("diag.undefinedFootnote"),
            FindingKind::OrphanAsset => lmdv_i18n::t!("diag.orphanAsset"),
            FindingKind::OversizedImage => lmdv_i18n::t!("diag.oversizedImage"),
            FindingKind::MalformedImage => lmdv_i18n::t!("diag.malformedImage"),
        };
        rows = rows.child(
            row()
                .key(format!("diag-row-{index}"))
                .w_full()
                .gap(8.0)
                .center_y()
                .px(8.0)
                .py(5.0)
                .radius(kit.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_muted)
                .role("button")
                .label(format!("{label}: {} — {}", finding.detail, lmdv_i18n::t!("ann.line", "n" => finding.line + 1)))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.focus_diagnostic(index))
                .child(text(label).font(kit.ty.ui_medium).color(c.warning.fg).shrink())
                .child(text(finding.detail.clone()).font(kit.ty.small).color(c.text_base).truncate().grow(1.0))
                .child(text(lmdv_i18n::t!("ann.line", "n" => finding.line + 1)).font(kit.ty.small).color(c.text_faint)),
        );
    }
    Dialog::new("diagnostics", lmdv_i18n::t!("diag.title"))
        .open(true)
        .width(600.0)
        .on_close(|state: &mut WindowState| state.close_diagnostics())
        .child(
            text(lmdv_i18n::t!("diag.count", "n" => panel.findings.len()))
                .key("diag-count")
                .font(kit.ty.small)
                .color(c.text_muted)
                .w_full(),
        )
        .child(
            el().key("diag-scroll")
                .w_full()
                .max_h(420.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
        .child(text(lmdv_i18n::t!("diag.hint")).key("diag-hint").font(kit.ty.small).color(c.text_muted).w_full())
        .build(kit, layer);
}

fn human_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1024 * 1024 {
        return format!("{} KiB", bytes / 1024);
    }
    format!("{} MiB", bytes / (1024 * 1024))
}

fn snapshot_stamp(millis: u64) -> String {
    let secs = millis / 1000;
    let (year, month, day) = lmdv_io::local_civil_date(secs).unwrap_or((1970, 1, 1));
    let time = secs % 86_400;
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}", time / 3_600, (time / 60) % 60)
}

/// OI-224: the bounded version list. **Compare** loads a version into the
/// existing compare view; nothing is written until that view's Restore is used.
fn snapshot_history_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(panel) = state.ui.snapshots.as_ref() else { return };
    let mut rows = col().key("snap-rows").w_full().gap(2.0);
    if panel.entries.is_empty() {
        rows = rows.child(
            text(lmdv_i18n::t!("snap.empty"))
                .key("snap-empty")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full()
                .align(Align::Center),
        );
    }
    for (index, version) in panel.entries.iter().enumerate() {
        let label = lmdv_i18n::t!(
            "snap.entry",
            "date" => snapshot_stamp(version.saved_at_ms),
            "size" => human_bytes(version.bytes),
        );
        rows = rows.child(
            row()
                .key(format!("snap-row-{index}"))
                .w_full()
                .gap(8.0)
                .center_y()
                .px(8.0)
                .py(5.0)
                .radius(kit.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_muted)
                .role("button")
                .label(label.clone())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.compare_snapshot(index))
                .child(text(label).font(kit.ty.ui).color(c.text_base).truncate().grow(1.0))
                .child(
                    Button::new(lmdv_i18n::t!("compare.go"))
                        .variant(ButtonVariant::Outline)
                        .control_size(ControlSize::Small)
                        .on_press(move |state: &mut WindowState| state.compare_snapshot(index))
                        .build(kit)
                        .key(format!("snap-compare-{index}")),
                ),
        );
    }
    Dialog::new("snapshot-history", lmdv_i18n::t!("snap.title"))
        .open(true)
        .width(560.0)
        .on_close(|state: &mut WindowState| state.close_snapshots())
        .child(text(lmdv_i18n::t!("snap.hint")).key("snap-hint").font(kit.ty.small).color(c.text_muted).w_full())
        .child(
            el().key("snap-scroll")
                .w_full()
                .max_h(420.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
        .build(kit, layer);
}

/// OI-213: the note dialog. The note is a sidecar annotation; the Markdown
/// document itself is never edited here.
fn annotation_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(target) = state.ui.annotation.as_ref() else { return };
    let note = text_input(&state.annotation_note, kit.ty.ui)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key("annotation-note")
        .label(lmdv_i18n::t!("ann.note"))
        .placeholder(lmdv_i18n::t!("ann.hint"), c.text_faint)
        .return_inserts_newline(true)
        .min_h(120.0)
        .w_full()
        .on_edit(|state: &mut WindowState| &mut state.annotation_note)
        .on_input_key(|state: &mut WindowState, event, tx| state.annotation_note_key(event, tx));
    let save = Button::new(lmdv_i18n::t!("ann.save"))
        .variant(ButtonVariant::Contrast)
        .on_press(|state: &mut WindowState| state.save_annotation())
        .build(kit)
        .key("annotation-save");
    Dialog::new("annotation", lmdv_i18n::t!("ann.title"))
        .open(true)
        .width(460.0)
        .on_close(|state: &mut WindowState| state.close_annotation())
        .child(text(lmdv_i18n::t!("ann.hint")).key("annotation-hint").font(kit.ty.small).color(c.text_muted).w_full())
        .child(
            text(format!("{} · byte {}", target.block_key, target.range.start))
                .key("annotation-target")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full(),
        )
        .child(note)
        .child(save)
        .build(kit, layer);
}

/// OI-210: the named-workspace dialog. A row fills the name field; the three
/// buttons save the current tab set, reopen a saved one, or delete it. All
/// mutations go through `Prefs` and the pure helpers in `workspaces.rs`.
/// OI-245: the bookmark add/list/jump/delete dialog. Adding asks for a name;
/// the list panels reuse rows that jump or delete.
fn bookmark_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(panel) = state.ui.bookmark.as_ref() else { return };
    let title = match panel.action {
        crate::window::BookmarkAction::Add => lmdv_i18n::t!("bookmark.addTitle"),
        crate::window::BookmarkAction::Jump => lmdv_i18n::t!("bookmark.jumpTitle"),
        crate::window::BookmarkAction::Delete => lmdv_i18n::t!("bookmark.deleteTitle"),
        crate::window::BookmarkAction::List => lmdv_i18n::t!("bookmark.listTitle"),
    };
    let mut dialog = Dialog::new("bookmarks", title)
        .open(true)
        .width(460.0)
        .on_close(|state: &mut WindowState| state.close_bookmark_dialog());
    if panel.action == crate::window::BookmarkAction::Add {
        let name = text_input(&state.bookmark_name, kit.ty.ui)
            .multi_caret_click(rune::MultiCaretClick::Primary)
            .key("bookmark-name-input")
            .single_line()
            .label(lmdv_i18n::t!("bookmark.name"))
            .w_full()
            .on_edit(|state: &mut WindowState| &mut state.bookmark_name)
            .on_input_key(|state: &mut WindowState, event, tx| state.bookmark_name_key(event, tx));
        let add = Button::new(lmdv_i18n::t!("bookmark.add"))
            .variant(ButtonVariant::Contrast)
            .on_press(|state: &mut WindowState| state.submit_bookmark_add())
            .build(kit)
            .key("bookmark-add");
        let cancel = Button::new(lmdv_i18n::t!("msg.cancel"))
            .variant(ButtonVariant::Ghost)
            .on_press(|state: &mut WindowState| state.close_bookmark_dialog())
            .build(kit)
            .key("bookmark-cancel");
        dialog = dialog.child(name).child(row().key("bookmark-buttons").w_full().gap(8.0).child(add).child(cancel));
    } else {
        let hint = if panel.action == crate::window::BookmarkAction::Delete {
            lmdv_i18n::t!("bookmark.deleteHint")
        } else {
            lmdv_i18n::t!("bookmark.hint")
        };
        dialog = dialog.child(text(hint).key("bookmark-hint").font(kit.ty.small).color(c.text_muted).w_full());
        let mut rows = col().key("bookmark-rows").w_full().gap(2.0);
        if panel.bookmarks.is_empty() {
            rows = rows.child(
                text(lmdv_i18n::t!("bookmark.empty"))
                    .key("bookmark-empty")
                    .font(kit.ty.small)
                    .color(c.text_faint)
                    .w_full()
                    .align(Align::Center),
            );
        }
        for (index, bookmark) in panel.bookmarks.iter().enumerate() {
            let label = bookmark.label.clone();
            rows = rows.child(
                row()
                    .key(format!("bookmark-row-{index}"))
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .px(8.0)
                    .py(5.0)
                    .radius(kit.radius.md)
                    .fill(c.layer_01)
                    .border(1.0, c.border_muted)
                    .role("button")
                    .label(label.clone())
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .on_press(move |state: &mut WindowState, tx: &mut Tx| {
                        state.activate_bookmark_row(index, tx);
                    })
                    .child(text(label).font(kit.ty.ui).color(c.text_base).truncate()),
            );
        }
        dialog = dialog.child(
            el().key("bookmark-list-scroll")
                .w_full()
                .max_h(240.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        );
    }
    dialog.build(kit, layer);
}

fn workspaces_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(panel) = state.ui.workspaces.as_ref() else { return };
    let title = match panel.action {
        WorkspaceAction::Save => lmdv_i18n::t!("workspace.saveTitle"),
        WorkspaceAction::Restore => lmdv_i18n::t!("workspace.restoreTitle"),
        WorkspaceAction::Delete => lmdv_i18n::t!("workspace.deleteTitle"),
    };
    let name = text_input(&state.workspace_name, kit.ty.ui)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key("workspace-name-input")
        .single_line()
        .label(lmdv_i18n::t!("workspace.name"))
        .w_full()
        .on_edit(|state: &mut WindowState| &mut state.workspace_name)
        .on_input_key(|state: &mut WindowState, event, tx| state.workspace_name_key(event, tx));
    let mut rows = col().key("workspace-rows").w_full().gap(2.0);
    if panel.names.is_empty() {
        rows = rows.child(
            text(lmdv_i18n::t!("workspace.empty"))
                .key("workspace-empty")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full()
                .align(Align::Center),
        );
    }
    for (index, workspace) in panel.names.iter().enumerate() {
        rows = rows.child(
            row()
                .key(format!("workspace-row-{index}"))
                .w_full()
                .gap(8.0)
                .center_y()
                .px(8.0)
                .py(5.0)
                .radius(kit.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_muted)
                .role("button")
                .label(workspace.clone())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut WindowState| state.select_workspace(index))
                .child(text(workspace.clone()).font(kit.ty.ui).color(c.text_base).truncate()),
        );
    }
    let save = Button::new(lmdv_i18n::t!("cmd.workspaceSave"))
        .variant(if panel.action == WorkspaceAction::Save { ButtonVariant::Contrast } else { ButtonVariant::Outline })
        .on_press(|state: &mut WindowState| state.save_workspace())
        .build(kit)
        .key("workspace-save");
    let restore = Button::new(lmdv_i18n::t!("cmd.workspaceRestore"))
        .variant(if panel.action == WorkspaceAction::Restore {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Outline
        })
        .on_press(|state: &mut WindowState| state.restore_workspace())
        .build(kit)
        .key("workspace-restore");
    let delete = Button::new(lmdv_i18n::t!("cmd.workspaceDelete"))
        .variant(ButtonVariant::Danger)
        .on_press(|state: &mut WindowState| state.delete_workspace())
        .build(kit)
        .key("workspace-delete");
    Dialog::new("workspaces", title)
        .open(true)
        .width(460.0)
        .on_close(|state: &mut WindowState| state.close_workspaces())
        .child(name)
        .child(
            el().key("workspace-list-scroll")
                .w_full()
                .max_h(240.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
        .child(row().key("workspace-buttons").w_full().gap(8.0).child(save).child(restore).child(delete))
        .build(kit, layer);
}

/// OI-244: the rename form and its mandatory link-rewrite confirmation.
fn rename_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(dialog) = state.ui.rename.as_ref() else { return };
    match dialog {
        crate::window::RenameDialog::Form(form) => {
            let name = text_input(&state.rename_name, kit.ty.ui)
                .multi_caret_click(rune::MultiCaretClick::Primary)
                .key(RENAME_NAME_KEY)
                .single_line()
                .label(lmdv_i18n::t!("rename.name"))
                .w_full()
                .on_edit(|state: &mut WindowState| &mut state.rename_name)
                .on_input_key(|state: &mut WindowState, event, tx| state.rename_input_key(event, tx));
            let folder = text_input(&state.rename_folder, kit.ty.ui)
                .multi_caret_click(rune::MultiCaretClick::Primary)
                .key(RENAME_FOLDER_KEY)
                .single_line()
                .label(lmdv_i18n::t!("rename.folder"))
                .w_full()
                .grow(1.0)
                .on_edit(|state: &mut WindowState| &mut state.rename_folder)
                .on_input_key(|state: &mut WindowState, event, tx| state.rename_input_key(event, tx));
            let browse = Button::new(lmdv_i18n::t!("rename.browse"))
                .variant(ButtonVariant::Outline)
                .on_press(|state: &mut WindowState, tx: &mut Tx| state.choose_rename_folder(tx))
                .build(kit)
                .key("rename-browse");
            let submit = Button::new(lmdv_i18n::t!("rename.rename"))
                .variant(ButtonVariant::Contrast)
                .on_press(|state: &mut WindowState| state.submit_rename_form())
                .build(kit)
                .key("rename-submit");
            let cancel = Button::new(lmdv_i18n::t!("msg.cancel"))
                .variant(ButtonVariant::Ghost)
                .on_press(|state: &mut WindowState| state.close_rename_dialog())
                .build(kit)
                .key("rename-cancel");
            let mut body = col()
                .key("rename-body")
                .w_full()
                .gap(10.0)
                .child(
                    text(lmdv_i18n::t!("rename.hint"))
                        .key("rename-hint")
                        .font(kit.ty.small)
                        .color(c.text_muted)
                        .w_full(),
                )
                .child(
                    text(form.old_path.display().to_string())
                        .key("rename-old-path")
                        .font(kit.ty.small)
                        .color(c.text_faint)
                        .w_full(),
                )
                .child(name)
                .child(row().key("rename-folder-row").w_full().gap(8.0).child(folder).child(browse));
            if form.scanning {
                body = body.child(
                    text(lmdv_i18n::t!("rename.scanning"))
                        .key("rename-scanning")
                        .font(kit.ty.small)
                        .color(c.text_muted)
                        .w_full(),
                );
            }
            if let Some(error) = &form.error {
                body =
                    body.child(text(error.clone()).key("rename-error").font(kit.ty.small).color(c.danger.fg).w_full());
            }
            body = body.child(row().key("rename-actions").w_full().gap(8.0).justify_end().child(submit).child(cancel));
            Dialog::new("rename", lmdv_i18n::t!("rename.title"))
                .open(true)
                .width(520.0)
                .fit()
                .on_close(|state: &mut WindowState| state.close_rename_dialog())
                .child(body)
                .build(kit, layer);
        }
        crate::window::RenameDialog::Confirm(confirm) => {
            let old = confirm.old_path.display().to_string();
            let new = confirm.new_path.display().to_string();
            let mut body = col().key("rename-confirm-body").w_full().gap(8.0).child(
                text(lmdv_i18n::t!("rename.confirmBody", "old" => old, "new" => new))
                    .key("rename-confirm-text")
                    .font(kit.ty.ui)
                    .color(c.text_base)
                    .w_full(),
            );
            let mut rows = col().key("rename-affected-rows").w_full().gap(2.0);
            let mut dirty_names = Vec::new();
            if confirm.affected.is_empty() {
                rows = rows.child(
                    text(lmdv_i18n::t!("rename.noLinks"))
                        .key("rename-no-links")
                        .font(kit.ty.small)
                        .color(c.text_faint)
                        .w_full(),
                );
            }
            for (index, entry) in confirm.affected.iter().enumerate() {
                let path = entry.path.display().to_string();
                let count = lmdv_i18n::t!("rename.linkCount", "n" => entry.links);
                let detail = if entry.dirty {
                    dirty_names.push(path.clone());
                    format!("{count} · {}", lmdv_i18n::t!("rename.dirtyMark"))
                } else {
                    count
                };
                let label = format!("{path} — {detail}");
                rows = rows.child(
                    row()
                        .key(format!("rename-affected-{index}"))
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .px(8.0)
                        .py(5.0)
                        .radius(kit.radius.md)
                        .fill(c.layer_01)
                        .border(1.0, c.border_muted)
                        .role("listitem")
                        .label(label)
                        .child(text(path).font(kit.ty.ui_medium).color(c.text_base).truncate().grow(1.0))
                        .child(text(detail).font(kit.ty.small).color(c.text_muted).shrink()),
                );
            }
            body = body.child(
                el().key("rename-affected-scroll")
                    .w_full()
                    .max_h(240.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec { stick_bottom: false })
                    .child(rows),
            );
            if !dirty_names.is_empty() {
                let names = dirty_names.join(", ");
                body = body.child(
                    text(lmdv_i18n::t!("rename.dirtyWarning", "names" => names))
                        .key("rename-dirty-warning")
                        .font(kit.ty.small)
                        .color(c.danger.fg)
                        .w_full(),
                );
            }
            if let Some(error) = &confirm.error {
                body = body.child(
                    text(error.clone()).key("rename-confirm-error").font(kit.ty.small).color(c.danger.fg).w_full(),
                );
            }
            let proceed = Button::new(lmdv_i18n::t!("rename.continue"))
                .variant(ButtonVariant::Contrast)
                .on_press(|state: &mut WindowState| state.confirm_rename())
                .build(kit)
                .key("rename-continue");
            let cancel = Button::new(lmdv_i18n::t!("msg.cancel"))
                .variant(ButtonVariant::Ghost)
                .on_press(|state: &mut WindowState| state.close_rename_dialog())
                .build(kit)
                .key("rename-cancel");
            body = body.child(row().key("rename-actions").w_full().gap(8.0).justify_end().child(proceed).child(cancel));
            Dialog::new("rename-confirm", lmdv_i18n::t!("rename.confirmTitle"))
                .open(true)
                .width(600.0)
                .fit()
                .on_close(|state: &mut WindowState| state.close_rename_dialog())
                .child(body)
                .build(kit, layer);
        }
    }
}

/// OI-249: the folder-wide find/replace dialog. Nothing is written until the
/// user presses Replace all on a completed preview.
fn bulk_replace_dialog(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    if !state.bulk.open {
        return;
    }
    let Some(root) = state.bulk.root.as_deref().or_else(|| state.browser.root()) else { return };
    let c = &kit.c;
    let busy = state.bulk.writing;
    let find = text_input(&state.bulk_query, kit.ty.ui)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key(BULK_FIND_KEY)
        .single_line()
        .label(lmdv_i18n::t!("bulk.find"))
        .placeholder(lmdv_i18n::t!("bulk.findPlaceholder"), c.text_faint)
        .w_full()
        .disabled(busy)
        .on_edit(|state: &mut WindowState| &mut state.bulk_query)
        .on_input_change(|state: &mut WindowState, _| state.bulk_fields_changed())
        .on_input_key(|state: &mut WindowState, event, tx| state.bulk_input_key(event, tx));
    let replace = text_input(&state.bulk_replace, kit.ty.ui)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key(BULK_REPLACE_KEY)
        .single_line()
        .label(lmdv_i18n::t!("bulk.replace"))
        .placeholder(lmdv_i18n::t!("bulk.replace"), c.text_faint)
        .w_full()
        .disabled(busy)
        .on_edit(|state: &mut WindowState| &mut state.bulk_replace)
        .on_input_change(|state: &mut WindowState, _| state.bulk_fields_changed())
        .on_input_key(|state: &mut WindowState, event, tx| state.bulk_input_key(event, tx));
    let case = find_toggle_button(
        "bulk-case",
        "Aa",
        lmdv_i18n::t!("cm.matchCase"),
        state.bulk.options.case_sensitive,
        kit,
        |state, _| state.toggle_bulk_case(),
    );
    let whole = find_toggle_button(
        "bulk-whole-word",
        "W",
        lmdv_i18n::t!("cm.byWord"),
        state.bulk.options.whole_word,
        kit,
        |state, _| state.toggle_bulk_whole_word(),
    );
    let regex = find_toggle_button(
        "bulk-regex",
        ".*",
        lmdv_i18n::t!("cm.regexp"),
        state.bulk.options.regex,
        kit,
        |state, _| state.toggle_bulk_regex(),
    );

    let mut results = col().key("bulk-results").w_full().gap(6.0);
    if state.bulk.scanning {
        results = results.child(
            text(lmdv_i18n::t!("bulk.scanning")).key("bulk-scanning").font(kit.ty.small).color(c.text_muted).w_full(),
        );
    }
    if state.bulk.writing {
        results = results.child(
            text(lmdv_i18n::t!("bulk.writing")).key("bulk-writing").font(kit.ty.small).color(c.text_muted).w_full(),
        );
    }
    if let Some(error) = &state.bulk.error {
        results = results.child(text(error.clone()).key("bulk-error").font(kit.ty.small).color(c.danger.fg).w_full());
    }
    if let Some(preview) = &state.bulk.preview {
        if preview.truncated {
            results = results.child(
                text(lmdv_i18n::t!("bulk.truncated"))
                    .key("bulk-truncated")
                    .font(kit.ty.small)
                    .color(c.warning.fg)
                    .w_full(),
            );
        }
        let scanned = lmdv_i18n::t!("bulk.scannedFiles", "n" => preview.scanned_files);
        let mut meta_row = row()
            .key("bulk-preview-meta")
            .w_full()
            .gap(8.0)
            .child(text(scanned).key("bulk-scanned-files").font(kit.ty.small).color(c.text_faint).grow(1.0));
        if preview.skipped_oversize > 0 {
            meta_row = meta_row.child(
                text(lmdv_i18n::t!("bulk.tooLarge", "n" => preview.skipped_oversize))
                    .key("bulk-too-large")
                    .font(kit.ty.small)
                    .color(c.text_faint),
            );
        }
        results = results.child(meta_row);
        if preview.files.is_empty() {
            results = results.child(
                text(lmdv_i18n::t!("bulk.noMatches"))
                    .key("bulk-no-matches")
                    .font(kit.ty.small)
                    .color(c.text_faint)
                    .w_full(),
            );
        }
        for (file_index, file) in preview.files.iter().enumerate() {
            let count = lmdv_i18n::t!("bulk.matchCount", "n" => file.matches.len());
            let mut block = col()
                .key(format!("bulk-file-{file_index}"))
                .w_full()
                .gap(2.0)
                .px(8.0)
                .py(5.0)
                .radius(kit.radius.md)
                .fill(c.layer_01)
                .border(1.0, c.border_muted)
                .role("listitem")
                .label(format!("{} — {count}", file.relative))
                .child(
                    row()
                        .key(format!("bulk-file-head-{file_index}"))
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(file.relative.clone())
                                .key(format!("bulk-file-name-{file_index}"))
                                .font(kit.ty.ui_medium)
                                .color(c.text_base)
                                .truncate()
                                .grow(1.0),
                        )
                        .child(
                            text(count)
                                .key(format!("bulk-file-count-{file_index}"))
                                .font(kit.ty.small)
                                .color(c.text_muted)
                                .shrink(),
                        ),
                );
            for (match_index, found) in file.matches.iter().enumerate() {
                let line = lmdv_i18n::t!("bulk.line", "line" => found.line);
                let old = lmdv_i18n::t!("bulk.oldSnippet", "text" => found.old_snippet);
                let new = lmdv_i18n::t!("bulk.newSnippet", "text" => found.new_snippet);
                block = block.child(
                    row()
                        .key(format!("bulk-match-{file_index}-{match_index}"))
                        .w_full()
                        .gap(6.0)
                        .child(
                            text(line)
                                .key(format!("bulk-line-{file_index}-{match_index}"))
                                .font(kit.ty.small)
                                .color(c.text_muted)
                                .shrink(),
                        )
                        .child(
                            text(old)
                                .key(format!("bulk-old-{file_index}-{match_index}"))
                                .font(kit.ty.small)
                                .color(c.text_base)
                                .truncate()
                                .grow(1.0),
                        )
                        .child(text("→").font(kit.ty.small).color(c.text_faint).shrink())
                        .child(
                            text(new)
                                .key(format!("bulk-new-{file_index}-{match_index}"))
                                .font(kit.ty.small)
                                .color(c.text_base)
                                .truncate()
                                .grow(1.0),
                        ),
                );
            }
            results = results.child(block);
        }
    }
    if let Some(report) = &state.bulk.report {
        let updated = if report.updated.is_empty() {
            lmdv_i18n::t!("bulk.none").to_owned()
        } else {
            report.updated.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", ")
        };
        let skipped = if report.skipped.is_empty() {
            lmdv_i18n::t!("bulk.none").to_owned()
        } else {
            report
                .skipped
                .iter()
                .map(|entry| {
                    let reason = match entry.reason {
                        crate::bulk_replace::BulkSkipReason::ChangedSincePreview => {
                            lmdv_i18n::t!("bulk.reasonChanged")
                        }
                        crate::bulk_replace::BulkSkipReason::DirtyBuffer => lmdv_i18n::t!("bulk.reasonDirty"),
                        crate::bulk_replace::BulkSkipReason::Failed => lmdv_i18n::t!("bulk.reasonFailed"),
                    };
                    match &entry.detail {
                        Some(detail) => format!("{} ({reason}: {detail})", entry.path.display()),
                        None => format!("{} ({reason})", entry.path.display()),
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        results = results.child(
            text(lmdv_i18n::t!("bulk.report", "updated" => updated, "skippedList" => skipped))
                .key("bulk-report")
                .font(kit.ty.small)
                .color(c.text_muted)
                .w_full(),
        );
    }

    let can_replace =
        state.bulk.preview.as_ref().is_some_and(|preview| !preview.files.is_empty() && !preview.truncated)
            && !state.bulk.scanning
            && !state.bulk.writing;
    let preview_button = Button::new(lmdv_i18n::t!("bulk.preview"))
        .variant(ButtonVariant::Outline)
        .disabled(state.bulk.scanning || busy)
        .on_press(|state: &mut WindowState| state.start_bulk_preview())
        .build(kit)
        .key("bulk-preview");
    let replace_all = Button::new(lmdv_i18n::t!("bulk.replaceAll"))
        .variant(ButtonVariant::Contrast)
        .disabled(!can_replace)
        .on_press(|state: &mut WindowState| state.start_bulk_replace())
        .build(kit)
        .key("bulk-replace-all");
    let cancel = Button::new(lmdv_i18n::t!("msg.cancel"))
        .variant(ButtonVariant::Ghost)
        .disabled(busy)
        .on_press(|state: &mut WindowState| state.close_bulk_dialog())
        .build(kit)
        .key("bulk-cancel");

    let body = col()
        .key("bulk-body")
        .w_full()
        .gap(10.0)
        .child(text(lmdv_i18n::t!("bulk.hint")).key("bulk-hint").font(kit.ty.small).color(c.text_muted).w_full())
        .child(
            text(lmdv_i18n::t!("bulk.scope", "path" => root.display().to_string()))
                .key("bulk-scope")
                .font(kit.ty.small)
                .color(c.text_faint)
                .w_full(),
        )
        .child(find)
        .child(replace)
        .child(row().key("bulk-options").w_full().gap(4.0).center_y().child(case).child(whole).child(regex))
        .child(
            el().key("bulk-results-scroll")
                .w_full()
                .max_h(280.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(results),
        )
        .child(
            row()
                .key("bulk-actions")
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(preview_button)
                .child(replace_all)
                .child(cancel),
        );
    Dialog::new("bulk-replace", lmdv_i18n::t!("bulk.title"))
        .open(true)
        .width(680.0)
        .fit()
        .on_close(|state: &mut WindowState| state.close_bulk_dialog())
        .child(body)
        .build(kit, layer);
}

/// OI-209: a small raised card over the article for the link under the pointer.
/// The target is read from the in-memory parse cache by the hover handler; this
/// view only draws the text the handler already collected.
fn link_peek_popover(state: &WindowState, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    let Some(peek) = state.link_peek() else { return };
    // OI-236: never anchor a card at a generic point. `show_link_peek` only
    // stores a peek once Rune reports a real hit box; this guard keeps the
    // invariant even for a peek injected by a scene or a test.
    let Some(rect) = peek.rect else { return };
    let mut body = col().key("link-peek").padding(10.0).gap(3.0).max_w(340.0).a11y_hidden();
    if !peek.title.is_empty() {
        body = body
            .child(text(peek.title.clone()).key("link-peek-title").font(kit.ty.ui_medium).color(c.text_base).wrap());
    }
    if !peek.summary.is_empty() {
        body = body
            .child(text(peek.summary.clone()).key("link-peek-summary").font(kit.ty.small).color(c.text_muted).wrap());
    }
    body = body.child(
        text(lmdv_i18n::t!("pane.lineN", "n" => peek.line))
            .key("link-peek-line")
            .font(kit.ty.small)
            .color(c.text_faint),
    );
    let surface = popover::raised(kit, body, kit.radius.md);
    // OI-219: anchor to a hidden zero-size element at the hovered link's hit
    // box, not to the article viewport. The key changes as the pointer moves
    // between links, so the card follows the link. The box is window points;
    // the bottom-left is the same point the slash panel anchors at.
    let [x, y, _, h] = rect;
    layer.push(el().key(peek.anchor_key.clone()).absolute(x, y + h).size(0.0, 0.0));
    layer.push(popover::anchored(kit, surface, &peek.anchor_key, Placement::TopStart, 6.0));
}

/// OI-230: map one selection line box into the root layer's window points.
///
/// `Cx::selection_rects` and `Cx::field_selection_rects` report layout points:
/// an ancestor's `El::scale` is deliberately left out (Rune expects the view
/// to map them through that ancestor itself). `scale` is the ancestor's drawn
/// size over its laid-out size and `origin` its layout origin; lmdv draws its
/// article and source field at unity scale today, so the common path is the
/// identity. Keeping the transform explicit means a scaled surface needs only
/// a value change here, not a rewrite of the anchor logic.
fn selection_box_to_window(box_: [f32; 4], origin: [f32; 2], scale: f32) -> [f32; 4] {
    if !scale.is_finite() || scale <= 0.0 || (scale - 1.0).abs() < f32::EPSILON {
        return box_;
    }
    [
        origin[0] + (box_[0] - origin[0]) * scale,
        origin[1] + (box_[1] - origin[1]) * scale,
        box_[2] * scale,
        box_[3] * scale,
    ]
}

/// OI-221/OI-230: the selection stats popup, anchored at the selected glyphs.
///
/// The card is pure text: no button, field or press handler, and an a11y-hidden
/// layer, so it cannot take the selection or the keyboard. `keeps_text_selection`
/// additionally keeps a press on the card (and a drag starting on it) from
/// clearing the selection or changing focus, as a web selection toolbar does.
///
/// The anchor is a hidden zero-size element at the focus end's selection line
/// box: `Cx::selection_rects` for the reader article, `Cx::field_selection_rects`
/// (plus the field key) for the editor source. Reading the boxes re-runs this
/// view when they appear, move or leave, so the card follows a scroll or a
/// changed selection. It is mounted only for a non-empty, on-screen selection
/// and never while a press is still making it (`SelectionChange::dragging`).
fn selection_stats_popover(state: &WindowState, cx: &Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    let Some((_, stats)) = state.selection_stats.as_ref() else { return };
    if state.selection_stats_dragging && !state.selection_stats_scene {
        return;
    }
    let c = &kit.c;

    let anchor = if state.selection_stats_scene {
        // The debug scene injects a selection no `Tx` can hold, so there are no
        // glyph boxes to read. Keep the old fixed point for that one scene.
        let [width, _] = cx.layout_size("window-body").unwrap_or([1100.0, 760.0]);
        [width - 24.0, 92.0]
    } else {
        // Which surface owns the selection, and for the editor which field key.
        let (viewer, field_key) = match state.active_tab() {
            Some(tab) if tab.view.mode == Mode::Viewer => (true, None),
            Some(tab) => {
                let key = tab.view.editor.as_ref().and_then(|editor| {
                    if editor.block_mode_active() {
                        editor.active_block().map(crate::block_ui::block_field_key)
                    } else {
                        Some(SOURCE_FIELD_KEY.to_owned())
                    }
                });
                (false, key)
            }
            None => return,
        };

        // One box per selected line, in reading order. Empty for a caret-only
        // selection, a field that lost focus, or unmounted virtual rows.
        let rects = if viewer {
            cx.selection_rects()
        } else {
            field_key.as_deref().map(|key| cx.field_selection_rects(key)).unwrap_or_default()
        };
        if rects.is_empty() {
            return;
        }
        // The focus end is where the pointer is: first box for a backward
        // selection, last otherwise. This is `TextSelection::backward`, captured
        // by the `on_selection_change` watcher (or the editor session in `poll`).
        let focus =
            if state.selection_stats_backward { rects.first() } else { rects.last() }.copied().expect("non-empty");

        // Boxes are unclipped, so a selection scrolled out of sight still has
        // one. Hide the card unless its focus box overlaps the surface's rect.
        let surface_key = if viewer { reader::ARTICLE_SCROLL_KEY } else { field_key.as_deref().unwrap_or("") };
        if let Some(viewport) = cx.window_layout(surface_key)
            && (focus[1] + focus[3] <= viewport[1]
                || focus[1] >= viewport[1] + viewport[3]
                || focus[0] + focus[2] <= viewport[0]
                || focus[0] >= viewport[0] + viewport[2])
        {
            return;
        }

        // Map the layout box into root-layer points through any ancestor scale.
        let (origin, scale) = match (cx.layout("content-pane"), state.selection_surface_drawn.get()) {
            (Some(layout), Some(drawn)) if layout[2] > 0.0 && drawn[2].is_finite() => {
                ([layout[0] + layout[2] / 2.0, layout[1] + layout[3] / 2.0], drawn[2] / layout[2])
            }
            _ => ([0.0, 0.0], 1.0),
        };
        let [x, y, w, _] = selection_box_to_window(focus, origin, scale);
        // Anchor at the focus box's top-right; the card sits just below it,
        // out of the reading column and clear of the dragged handle.
        [x + w, y]
    };
    layer.push(el().key(SELECTION_STATS_ANCHOR).absolute(anchor[0], anchor[1]).size(0.0, 0.0));

    let body = col()
        .key(SELECTION_STATS_KEY)
        .padding(8.0)
        .max_w(320.0)
        .a11y_hidden()
        .keeps_text_selection()
        .child(text(stats.label()).key("selection-stats-line").font(kit.ty.small).color(c.text_base).wrap());
    let surface = popover::raised(kit, body, kit.radius.md).keeps_text_selection();
    layer.push(
        popover::anchored(kit, surface, SELECTION_STATS_ANCHOR, Placement::BottomEnd, 6.0).keeps_text_selection(),
    );
}

/// The compact `?` key list (H-05): four groups — Reading, App, Editing, Tabs —
/// with localized key caps from the `key.*` catalog entries (`Strg`,
/// `Umschalt`, `Leertaste`, …). `?` again or Escape closes it.
fn help_dialog(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    let c = &kit.c;
    // OI-231: the compact list names the chords the user now answers to, as
    // the full Help tables and the palette command rows do.
    let overrides = state.shared().prefs().key_overrides.clone();
    // The dialog's title already says what this is; the hint explains the keys
    // that close it and where the full guide is.
    let mut rows = col().key("help-keys").w_full().gap(6.0).child(
        crate::help::inline_el(
            &crate::help::message_inline(lmdv_i18n::t!("keys.hint")),
            kit.ty.small,
            c.text_muted,
            kit,
        )
        .key("help-keys-description")
        .w_full(),
    );

    let reading: &[(&str, &[&str])] = &[
        (lmdv_i18n::t!("keys.scroll"), &["j", "k"]),
        (lmdv_i18n::t!("keys.page"), &["Space", "Shift+Space"]),
        (lmdv_i18n::t!("keys.heading"), &[".", ","]),
        (lmdv_i18n::t!("keys.topEnd"), &["g g", "G"]),
        (lmdv_i18n::t!("keys.find"), &["Ctrl+F"]),
        (lmdv_i18n::t!("keys.findMatch"), &["Enter", "Shift+Enter", "F3"]),
        (lmdv_i18n::t!("keys.textSize"), &["Ctrl+=", "Ctrl+-", "Ctrl+0"]),
    ];
    let app: &[(&str, &[&str])] = &[
        (lmdv_i18n::t!("keys.open"), &["Ctrl+O"]),
        (lmdv_i18n::t!("keys.paste"), &["Ctrl+V"]),
        (lmdv_i18n::t!("keys.edit"), &["Ctrl+E"]),
        (lmdv_i18n::t!("keys.save"), &["Ctrl+S"]),
        (lmdv_i18n::t!("keys.panels"), &["Ctrl+B", "Ctrl+I"]),
        (lmdv_i18n::t!("keys.searchFolder"), &["Ctrl+Shift+F"]),
        (lmdv_i18n::t!("keys.palette"), &["Ctrl+K"]),
        (lmdv_i18n::t!("keys.share"), &["Ctrl+Shift+E"]),
        (lmdv_i18n::t!("keys.copyRich"), &["Ctrl+Shift+C"]),
        (lmdv_i18n::t!("keys.print"), &["Ctrl+P"]),
        (lmdv_i18n::t!("keys.reload"), &["Ctrl+R", "F5"]),
        (lmdv_i18n::t!("keys.newWindow"), &["Ctrl+Shift+N"]),
        (lmdv_i18n::t!("keys.backForward"), &["Alt+Left", "Alt+Right"]),
        (lmdv_i18n::t!("keys.closeWindow"), &["Ctrl+Shift+W", "Ctrl+Q"]),
    ];
    let tabs: &[(&str, &[&str])] = &[
        (lmdv_i18n::t!("keys.newTab"), &["Ctrl+T"]),
        (lmdv_i18n::t!("keys.closeTab"), &["Ctrl+W"]),
        (lmdv_i18n::t!("keys.reopenTab"), &["Ctrl+Shift+T"]),
        (lmdv_i18n::t!("keys.nextTab"), &["Ctrl+Tab", "Ctrl+Shift+Tab"]),
        (lmdv_i18n::t!("keys.tabN"), &["Ctrl+1", "\u{2026}", "Ctrl+9"]),
        (lmdv_i18n::t!("keys.moveTab"), &["Ctrl+Shift+PgUp", "Ctrl+Shift+PgDn"]),
    ];
    rows = help_group(rows, lmdv_i18n::t!("keys.reading"), "reading", reading, kit, &overrides);
    rows = help_group(rows, lmdv_i18n::t!("keys.app"), "app", app, kit, &overrides);
    // The editor's own table is the single source of the editing chords
    // (E-23–E-31); the compact list only re-draws them with localized caps.
    rows = rows.child(el().w_full().h(1.0).my(6.0).fill(c.border_muted)).child(
        text(lmdv_i18n::t!("keys.editing"))
            .key("help-editing-heading")
            .font(kit.ty.small_medium)
            .color(c.text_base)
            .w_full(),
    );
    for (index, (label, keys)) in crate::edit_ui::editor_keys().iter().enumerate() {
        let chords: Vec<&str> = keys.split(" \u{b7} ").collect();
        rows = rows.child(help_key_row(&format!("help-editing-{index}"), label, &chords, kit, &overrides));
    }
    rows = help_group(rows, lmdv_i18n::t!("keys.tabs"), "tabs", tabs, kit, &overrides);

    Dialog::new("help", lmdv_i18n::t!("cmd.keys"))
        .open(state.help_view() == Some(HelpView::Shortcuts))
        .fit()
        .on_close(|state: &mut WindowState| state.close_help())
        .child(
            col()
                .key("help-keys-scroll")
                .w_full()
                .max_h(cx.layout_size("window-body").map_or(560.0, |[_, height]| (height - 200.0).clamp(160.0, 620.0)))
                .min_h(0.0)
                .px(16.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
        .build(kit, layer);
}

/// One compact-key group: a divider, the localized heading and one row per
/// entry (H-05).
fn help_group(
    rows: El,
    title: &str,
    group: &str,
    entries: &[(&str, &[&str])],
    kit: &Kit,
    overrides: &lmdv_core::ShortcutOverrides,
) -> El {
    let c = &kit.c;
    let mut rows = rows
        .child(el().w_full().h(1.0).my(6.0).fill(c.border_muted))
        .child(text(title).key(format!("help-{group}-heading")).font(kit.ty.small_medium).color(c.text_base).w_full());
    for (index, (label, chords)) in entries.iter().enumerate() {
        rows = rows.child(help_key_row(&format!("help-{group}-{index}"), label, chords, kit, overrides));
    }
    rows
}

/// One compact-key row: the action on the left and its localized caps on the
/// right (H-05).
///
/// `chords` are raw `Ctrl+Shift+E` spellings; [`crate::commands::keycaps`]
/// translates the names the catalogs carry. OI-231 resolves each chord through
/// the persisted overrides (`effective_chord`, the raw spelling behind
/// `effective_chord_text`/`effective_keys`) before drawing its caps, so the
/// compact list matches the full Help tables and the palette. A chord with no
/// command, or one whose empty override unbinds it, keeps its shipped cap. A
/// chord list is separated by a faint dot, a sequence ("g g") draws its caps
/// side by side, and the literal `…` marks the chords between two caps.
fn help_key_row(key: &str, label: &str, chords: &[&str], kit: &Kit, overrides: &lmdv_core::ShortcutOverrides) -> El {
    let c = &kit.c;
    let mut caps = row().gap(4.0).center_y().shrink();
    for (index, chord) in chords.iter().enumerate() {
        if index > 0 {
            caps = caps.child(text("\u{b7}").font(kit.ty.small).color(c.text_faint).a11y_hidden());
        }
        if *chord == "\u{2026}" {
            caps = caps.child(text("\u{2026}").font(kit.ty.small).color(c.text_faint));
            continue;
        }
        let effective = crate::commands::effective_chord(chord, overrides)
            .map(|(_, spelling)| spelling)
            .unwrap_or_else(|| (*chord).to_owned());
        let keys: Vec<String> = effective.split(' ').flat_map(crate::commands::keycaps).collect();
        caps = caps.child(rune_kit::Keybind::new(&keys).build(kit));
    }
    row()
        .key(key)
        .w_full()
        .gap(12.0)
        .center_y()
        .child(text(label).font(kit.ty.small).color(c.text_muted).grow(1.0).min_w(0.0).wrap())
        .child(caps)
}

/// The still, deterministic start page scene.
///
/// H-01/H-02: the page's recents, their ages, the Clear control and the
/// middle-click open all need rows. The scene seeds them in memory so a
/// headless run never rewrites the user's `recents.json`; the four ages cover
/// “minutes”, “hours”, “yesterday” and the short date.
pub fn scene_start(state: &mut WindowState) {
    state.reset_to_start_page();
    state.left.set_open(false);
    state.right.set_open(false);
    let now = crate::shared::unix_millis();
    state.shared().preview_recents([
        (std::path::PathBuf::from("/home/you/Notes/release-checklist.md"), now.saturating_sub(3 * 60_000)),
        (std::path::PathBuf::from("/home/you/Notes/reading/quiet-page.md"), now.saturating_sub(5 * 3_600_000)),
        (std::path::PathBuf::from("/home/you/Documents/v0.6.0-notes.md"), now.saturating_sub(30 * 3_600_000)),
        (std::path::PathBuf::from("/home/you/Documents/archive/old-plan.md"), now.saturating_sub(10 * 86_400_000)),
    ]);
    state.ui.now_unix_ms = now;
}

/// The start page in the sepia palette, for the project site and J-01 checks.
pub fn scene_start_sepia(state: &mut WindowState) {
    scene_start(state);
    state.scene_prefs(|prefs| prefs.theme = ThemePref::Sepia);
}

/// Three synthetic documents so the strip, panes and source preview are all
/// visible without touching the filesystem.
pub fn scene_tabs(state: &mut WindowState) {
    state.reset_to_start_page();
    state.open_synthetic("Welcome to lmdv", WELCOME_MARKDOWN);
    state.open_synthetic("Reading notes", READING_MARKDOWN);
    state.open_synthetic("A note being edited", EDITING_MARKDOWN);
    state.activate_index(1);
    // T-02: the three tabs are pasted documents, so their leading mark is the
    // clipboard. T-03: the front tab has just been saved, so it shows the check
    // while the flash lasts.
    if let Some(doc) = state.active_document_id() {
        state.editor.saved_flash_until = Some(60.0);
        state.saved_flash_docs.insert(doc);
    }
    state.left.set_open(true);
    state.right.set_open(true);
    state.ui.notice = None;
    state.ui.help = None;
}

/// T-17's overflow strip: enough tabs that even the kit's 28-point minimum
/// widths do not fit, so the strip scrolls and its ⌄ list is showing with the
/// front tab marked ● and New tab after the separator.
pub fn scene_tab_overflow(state: &mut WindowState) {
    state.reset_to_start_page();
    for index in 1..=44 {
        state.open_synthetic(&format!("Note {index}"), &format!("# Note {index}\n\nBody.\n"));
    }
    state.activate_index(1);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
    state.open_tab_list();
}

/// The tab scene with the compact shortcut list open (R-11's `?`).
pub fn scene_help(state: &mut WindowState) {
    scene_tabs(state);
    state.open_help(HelpView::Shortcuts);
}

/// The tab scene with the full localized guide open (F1 / `app.help`).
pub fn scene_help_full(state: &mut WindowState) {
    scene_tabs(state);
    // The guide is the subject: keep the narrow-window scene's panes folded so
    // the modal is the only thing above the article.
    state.left.set_open(false);
    state.right.set_open(false);
    state.open_help(HelpView::Full);
}

/// The tab scene with the tab context menu open: T-18's items for a pasted
/// tab (Save as… is live, the path items are not), plus a closed tab to
/// reopen.
pub fn scene_tab_menu(state: &mut WindowState) {
    scene_tabs(state);
    // A tab closed just before: “Reopen closed tab” is enabled (T-07).
    let extra = state.open_synthetic("Closed note", "# Closed note\n\nText.\n");
    state.close_tab(extra);
    state.activate_index(1);
    if let Some(tab) = state.active_tab().map(|tab| tab.id) {
        state.show_tab_menu(tab, PointerPress { x: 180.0, y: 74.0 });
    }
}

/// [`scene_tab_menu`] on a file's tab: Copy path and Show in File Explorer
/// are live, Save as… is not (T-18's per-kind matrix).
pub fn scene_tab_menu_file(state: &mut WindowState) {
    state.reset_to_start_page();
    state.open_path(browser_root().join("nested/deeper.md"));
    state.open_synthetic("Reading notes", READING_MARKDOWN);
    let extra = state.open_synthetic("Closed note", "# Closed note\n\nText.\n");
    state.close_tab(extra);
    state.left.set_open(false);
    state.right.set_open(false);
    state.activate_index(0);
    state.ui.notice = None;
    state.ui.help = None;
    if let Some(tab) = state.active_tab().map(|tab| tab.id) {
        state.show_tab_menu(tab, PointerPress { x: 180.0, y: 74.0 });
    }
}

/// The tab scene with T-16's hover card under the active tab: its full name,
/// its folder and its reading time.
pub fn scene_tab_card(state: &mut WindowState) {
    scene_tabs(state);
    if let Some(tab) = state.active_tab().map(|tab| tab.id) {
        state.show_tab_card_now(tab);
    }
}

/// OI-222: the hover card with an explicitly known saved modification time.
/// No filesystem call: the metadata is written into the synthetic document, as
/// a real load would write the `FileMeta` its job reports.
pub fn scene_tab_card_modified(state: &mut WindowState) {
    state.reset_to_start_page();
    let tab = state.open_synthetic_file(browser_root().join("notes.md"), READING_MARKDOWN);
    state.activate_tab(tab);
    if let Some(doc) = state.tab(tab).and_then(Tab::document) {
        doc.saved.borrow_mut().meta =
            lmdv_core::FileMeta { len: 512, mtime_ns: 1_797_244_200_000_000_000, dev: 1, ino: 2 };
    }
    state.show_tab_card_now(tab);
    state.left.set_open(true);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-221: the reader with a live selection and its stats popup. Headless mode
/// cannot make a Rune text selection, so the scene injects the stats a real
/// `poll_selection_stats` would compute and pins them for the frame.
pub fn scene_selection_stats(state: &mut WindowState) {
    scene_reader(state);
    let sample = "Selected words across two lines, with one CJK character 世.";
    if let Some(tab) = state.active_tab() {
        state.selection_stats = Some((tab.id, crate::reading_meta::SelectionStats::from_text(sample)));
        state.selection_stats_scene = true;
    }
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// The “Move tab to window…” chooser. With `LMDV_TEST_WINDOW` the headless
/// gate lists the second window by its published title; alone it shows the
/// disabled no-windows row.
pub fn scene_tab_window_menu(state: &mut WindowState) {
    scene_tabs(state);
    if let Some(tab) = state.active_tab().map(|tab| tab.id) {
        state.show_tab_window_menu(tab, Some(PointerPress { x: 180.0, y: 74.0 }));
    }
}

/// The file browser: a fixture folder, its tree, and a document in a nested
/// folder selected. `LMDV_BROWSER_ROOT` replaces the fixture root, so gates and
/// evidence runs can point at a temporary tree.
pub fn scene_browser(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    state.open_path(root.join("nested/deeper.md"));
    state.set_browser_root(root);
    state.left.set_open(true);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.ui.notice = None;
    state.ui.help = None;
}

/// The file browser with deterministic git badges, for the OI-227 tree proof.
/// No `git` process runs: the scene installs the snapshot the scenario would
/// have received from a completed status job.
pub fn scene_browser_git(state: &mut WindowState) {
    scene_browser(state);
    state.browser.git_scene_seed = true;
    state.seed_git_status_from_rows();
}

/// The file browser with a file's F-12 context menu open under its row, as
/// Shift+F10 draws it (built from the keyboard, then anchored by the view).
pub fn scene_browser_menu(state: &mut WindowState) {
    scene_browser(state);
    let Some(path) = state.active_path() else { return };
    state.show_browser_menu_keyboard_for(path, false);
}

/// The fixture (or `LMDV_BROWSER_ROOT`) folder the browser scenes show.
fn browser_root() -> std::path::PathBuf {
    std::env::var_os("LMDV_BROWSER_ROOT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures"))
}

/// One document rendered by the temporary P1 reader, outline closed.
pub fn scene_reader(state: &mut WindowState) {
    state.reset_to_start_page();
    state.open_synthetic("The quiet page", READER_MARKDOWN);
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.outline_filter.replace_text("");
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-214: the slide presentation of a synthetic, multi-slide document.
pub fn scene_presentation(state: &mut WindowState) {
    scene_reader(state);
    let Some(tab) = state.active_tab() else { return };
    let (Some(doc), Some(model)) = (tab.document_id(), tab.view.reader.clone()) else { return };
    state.presentation = crate::window::PresentationState {
        open: true,
        slides: crate::presentation::split(&model),
        index: 0,
        doc: Some(doc),
        opener: None,
    };
}

/// OI-215: the reader with focus mode on and a known caret, so the two dim
/// bands appear in the headless tree without waiting for a scroll report.
pub fn scene_focus_mode(state: &mut WindowState) {
    scene_reader(state);
    let mut prefs = state.shared().prefs().clone();
    prefs.reader.focus_mode = true;
    state.shared().preview_prefs(prefs);
    state.focus.scroll = crate::reader::ScrollSnapshot { offset: 300.0, max: 1200.0, viewport: 700.0 };
    state.focus.caret_y = Some(650.0);
}

/// OI-207: one synthetic document links to another, and the target's
/// backlinks panel is open. No disk I/O: both documents are ready in memory.
pub fn scene_backlinks(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    state.open_synthetic_file(root.join("index.md"), "Before [the target](./target.md) after.\n");
    let target = state.open_synthetic_file(root.join("target.md"), "# Target\n\nThe linked page.\n");
    state.activate_tab(target);
    state.open_backlinks();
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-208: two ready documents, a typed query and the result panel open.
pub fn scene_content_search(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    state.open_synthetic_file(root.join("notes.md"), "# Notes\n\nAkeneo and akeneo.\n");
    state.open_synthetic_file(root.join("other.md"), "# Other\n\nAkeneo elsewhere.\n");
    state.content_search_query.replace_text("akeneo");
    state.open_content_search(None);
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-212: two in-memory documents with the read-only diff open.
pub fn scene_compare(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    state.open_synthetic_file(root.join("old.md"), "# Old\n\nThe same line.\nA removed line.\n");
    state.open_synthetic_file(root.join("new.md"), "# New\n\nThe same line.\nAn added line.\n");
    state.open_compare();
    state.run_compare();
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-223: a document with deterministic findings, computed purely from its
/// parsed model and a fabricated inventory — no files are read by the scene.
pub fn scene_diagnostics(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    let text = "# Same\n\n[ok](present.md) [bad](gone.md)\n\n![pic](assets/pic.png)\n\nText[^missing].\n\n# Same\n";
    state.open_synthetic_file(root.join("diagnostics.md"), text);
    let Some(doc) = state.active_document_id() else { return };
    let model = lmdv_md::parse(text);
    let files = crate::diagnostics::Inventory::new([("present.md".to_owned(), 12), ("assets/pic.png".to_owned(), 64)]);
    let findings = crate::diagnostics::collect(&model, Some(&files), crate::diagnostics::MAX_IMAGE_BYTES);
    state.ui.diagnostics = Some(crate::window::DiagnosticsPanel { doc, findings });
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-224: a version list that does not need real files on disk.
pub fn scene_snapshot_history(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    let path = root.join("note.md");
    state.open_synthetic_file(path.clone(), "# Note\n\nCurrent text.\n");
    let Some(doc) = state.active_document_id() else { return };
    let entries = (0..4)
        .map(|index| lmdv_io::SnapshotMeta {
            id: format!("abc123{index:04}"),
            saved_at_ms: 1_735_689_600_000 + index * 3_600_000,
            bytes: 512 + index * 128,
            source_path: path.to_string_lossy().into_owned(),
        })
        .collect();
    state.ui.snapshots = Some(crate::window::SnapshotPanel { doc, path, entries });
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-224: the saved version against the live document, with Restore offered.
pub fn scene_snapshot_restore(state: &mut WindowState) {
    scene_snapshot_history(state);
    let Some(panel) = state.ui.snapshots.take() else { return };
    let Some(first) = panel.entries.first().cloned() else { return };
    let old = "# Note\n\nAn earlier sentence.\n";
    let new = "# Note\n\nCurrent text.\n";
    let rows = crate::diff_view::rows(old, new);
    let left = crate::window::CompareDoc {
        doc: panel.doc,
        path: panel.path.clone(),
        title: lmdv_i18n::t!("snap.version", "id" => &first.id[first.id.len().saturating_sub(8)..]),
    };
    let right = crate::window::CompareDoc { doc: panel.doc, path: panel.path.clone(), title: "note.md".to_owned() };
    let restore =
        crate::window::SnapshotRestore { doc: panel.doc, id: first.id, path: panel.path, text: old.to_owned() };
    state.ui.compare = Some(crate::window::CompareState {
        left: Some(left),
        right: Some(right),
        rows,
        diff_open: true,
        left_text: Some(old.to_owned()),
        right_text: Some(new.to_owned()),
        restore: Some(restore),
    });
}

/// OI-213: a sidecar note on a paragraph, with its margin mark and note dialog.
pub fn scene_annotations(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    let path = root.join("notes.md");
    let tab = state.open_synthetic_file(path.clone(), "# Notes\n\nA paragraph to annotate.\n");
    state.activate_tab(tab);
    let model = state.active_tab().and_then(|tab| tab.view.reader.clone());
    if let Some(model) = model
        && let Some(span) = model.block_spans.get(1)
    {
        state.annotations.add(lmdv_io::annotations::Annotation {
            document: path.to_string_lossy().into_owned(),
            block_key: span.key.clone(),
            range: span.source.clone(),
            note: "Check this paragraph".to_owned(),
        });
        state.annotation_note.replace_text("Another note for this paragraph");
        state.ui.annotation = Some(crate::window::AnnotationTarget {
            doc: state.active_document_id().unwrap_or(lmdv_core::DocumentId(0)),
            path,
            block_key: span.key.clone(),
            range: span.source.clone(),
        });
    }
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-210: a saved workspace and its restore dialog, both built in memory.
pub fn scene_workspaces(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    state.open_synthetic_file(root.join("one.md"), "# One\n\nFirst.\n");
    state.open_synthetic_file(root.join("two.md"), "# Two\n\nSecond.\n");
    state.workspace_name.replace_text("Reading");
    state.save_workspace();
    state.open_workspaces(crate::window::WorkspaceAction::Restore);
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-244: the rename form with the current name and folder fields, no I/O.
pub fn scene_rename_form(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    let target = state.open_synthetic_file(root.join("target.md"), "# Target\n\nThe linked page.\n");
    state.activate_tab(target);
    state.open_rename_dialog();
    state.rename_name.replace_text("renamed.md");
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-244: the link-rewrite confirmation with an in-memory open document and
/// an unopened folder row, matching the mandatory Continue/Cancel dialog.
pub fn scene_rename_confirm(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = browser_root();
    let index_path = root.join("index.md");
    let index = state.open_synthetic_file(
        index_path.clone(),
        "# Index\n\nSee [the target](./target.md), [a second](./target.md#part) and [[target]].\n",
    );
    let target_path = root.join("target.md");
    let target = state
        .open_synthetic_file(target_path.clone(), "# Target\n\n[back](./index.md)\n[[index]]\n\nThe linked page.\n");
    state.activate_tab(target);
    let target_doc = state.active_document_id().unwrap_or(lmdv_core::DocumentId(0));
    let index_doc = state.tab(index).and_then(Tab::document).map(|document| document.id);
    if let Some(document) = state.tab(index).and_then(|tab| tab.document()) {
        let len = document.text().text().len();
        document.apply(len..len, "\nEdited in memory.\n");
    }
    state.ui.rename = Some(crate::window::RenameDialog::Confirm(crate::window::RenameConfirm {
        doc: target_doc,
        old_path: target_path.clone(),
        new_path: root.join("archive/renamed.md"),
        affected: vec![
            crate::window::RenameAffected { path: index_path, doc: index_doc, links: 3, dirty: true },
            crate::window::RenameAffected { path: target_path, doc: Some(target_doc), links: 2, dirty: false },
            crate::window::RenameAffected { path: root.join("notes/other.md"), doc: None, links: 1, dirty: false },
        ],
        error: None,
    }));
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-249: the folder-wide replace dialog with a deterministic preview result
/// (two grouped files and their old/new snippets), no disk I/O.
pub fn scene_bulk_replace(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = lmdv_io::absolute_lexical(&browser_root());
    let notes = root.join("notes.md");
    let nested = root.join("nested/deeper.md");
    state.open_synthetic_file(notes.clone(), "# Notes\n\nThe quick brown fox.\nAnother quick note.\n");
    state.bulk.root = Some(root.clone());
    state.bulk.open = true;
    state.bulk_query.replace_text("quick");
    state.bulk_replace.replace_text("fast");
    state.bulk.request = Some(crate::bulk_replace::BulkRequest {
        root: root.clone(),
        query: "quick".to_owned(),
        replacement: "fast".to_owned(),
        options: lmdv_edit::FindOptions::default(),
    });
    state.bulk.preview = Some(crate::bulk_replace::BulkPreview {
        root: root.clone(),
        query: "quick".to_owned(),
        replacement: "fast".to_owned(),
        options: lmdv_edit::FindOptions::default(),
        files: vec![
            crate::bulk_replace::BulkFilePreview {
                path: nested.clone(),
                relative: "nested/deeper.md".to_owned(),
                meta: lmdv_core::FileMeta::default(),
                hash: [0; 32],
                eol: lmdv_core::Eol::Lf,
                had_bom: false,
                matches: vec![crate::bulk_replace::BulkMatch {
                    line: 5,
                    old: "quick".to_owned(),
                    old_snippet: "A quick example.".to_owned(),
                    new_snippet: "A fast example.".to_owned(),
                    range: 2..7,
                }],
            },
            crate::bulk_replace::BulkFilePreview {
                path: notes.clone(),
                relative: "notes.md".to_owned(),
                meta: lmdv_core::FileMeta::default(),
                hash: [0; 32],
                eol: lmdv_core::Eol::CrLf,
                had_bom: false,
                matches: vec![
                    crate::bulk_replace::BulkMatch {
                        line: 3,
                        old: "quick".to_owned(),
                        old_snippet: "The quick brown fox.".to_owned(),
                        new_snippet: "The fast brown fox.".to_owned(),
                        range: 4..9,
                    },
                    crate::bulk_replace::BulkMatch {
                        line: 4,
                        old: "quick".to_owned(),
                        old_snippet: "Another quick note.".to_owned(),
                        new_snippet: "Another fast note.".to_owned(),
                        range: 8..13,
                    },
                ],
            },
        ],
        scanned_files: 3,
        total_matches: 3,
        skipped_oversize: 0,
        truncated: false,
    });
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-209: the pointer over a local link whose target is already parsed.
pub fn scene_link_peek(state: &mut WindowState) {
    state.reset_to_start_page();
    let root = lmdv_io::absolute_lexical(&browser_root());
    let index = state.open_synthetic_file(root.join("index.md"), "See [the target](./target.md) here.\n");
    state.open_synthetic_file(root.join("target.md"), "# Target\n\nA short preview paragraph.\n");
    state.activate_tab(index);
    // OI-219: a measured link box, so the card is anchored to the link in the
    // headless tree rather than to the article viewport.
    state.show_link_peek(Some("./target.md"), Some([140.0, 220.0, 120.0, 18.0]));
    state.left.set_open(false);
    state.right.set_open(false);
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-051's modal ask before a non-Markdown local link is handed to the
/// desktop. The path is synthetic: a scene never touches the filesystem.
pub fn scene_external_open(state: &mut WindowState) {
    scene_reader(state);
    state.editor.prompt =
        Some(crate::editor::Prompt::OpenExternal { path: std::path::PathBuf::from("/home/you/Documents/manual.pdf") });
}

/// ADR-029's release notice for the headless tree gate.
///
/// The result is the same `UpdateChecked` completion a worker would post; it is
/// injected through the window's handler, so no request leaves the process and
/// a `--tree` proof shows the real dialog.
pub fn scene_update_notice(state: &mut WindowState) {
    scene_reader(state);
    let _ = state.apply_update_checked(Ok(Some((
        "v1.2.3".to_owned(),
        "https://github.com/LeandroMarceddu/lmdv-rs/releases/tag/v1.2.3".to_owned(),
    ))));
}

/// The reader in the sepia palette (J-01): the scheme reaches the chrome, the
/// article, the code and table tokens and the Mermaid style. The scene sets an
/// in-memory preference, so a snapshot never rewrites `prefs.json`.
pub fn scene_reader_sepia(state: &mut WindowState) {
    scene_reader(state);
    state.scene_prefs(|prefs| prefs.theme = ThemePref::Sepia);
}

/// The reader in the black palette (J-01), with the same in-memory rule.
pub fn scene_reader_black(state: &mut WindowState) {
    scene_reader(state);
    state.scene_prefs(|prefs| prefs.theme = ThemePref::Black);
}

/// The reader with the floating find bar open on a query that has matches
/// (R-16–R-19), for the headless snapshot and tree gate.
pub fn scene_reader_find(state: &mut WindowState) {
    scene_reader(state);
    state.show_reader_find("native");
}

/// OI-246: the reading find bar in regular-expression mode with a query that
/// hits several drawn runs and a whole-word toggle beside it.
pub fn scene_reader_find_regex(state: &mut WindowState) {
    scene_reader(state);
    state.show_reader_find(r"(?i)\b(native|markdown)\b");
    let mut tx = Tx::default();
    state.toggle_reader_find_regex(&mut tx);
    state.ui.notice = None;
}

/// Seeds two named bookmarks in memory for the OI-245 headless scenes.
fn seed_bookmark_scene(state: &mut WindowState) {
    scene_reader_outline(state);
    let Some(model) = state.active_reader() else { return };
    let Some(first) = model.block_spans.first() else { return };
    let second = model
        .headings
        .iter()
        .find(|heading| heading.text.contains("table"))
        .and_then(|heading| model.block_spans.get(heading.block))
        .or_else(|| model.block_spans.get(2));
    let mut entries = vec![("Opening".to_owned(), first.key.clone(), first.source.start, first.source.end)];
    if let Some(second) = second {
        entries.push(("Table".to_owned(), second.key.clone(), second.source.start, second.source.end));
    }
    let Some(key) = state.active_bookmark_key() else { return };
    state.scene_prefs(|prefs| prefs.set_bookmark_entries(&key, entries));
    state.ui.notice = None;
}

/// OI-245: the outline pane with the Bookmarks section under the headings.
pub fn scene_reader_bookmarks(state: &mut WindowState) {
    seed_bookmark_scene(state);
}

/// OI-245: the bookmark list dialog with both named positions.
pub fn scene_bookmark_dialog(state: &mut WindowState) {
    seed_bookmark_scene(state);
    let mut tx = Tx::default();
    state.open_bookmark_dialog(crate::window::BookmarkAction::List, &mut tx);
    state.ui.notice = None;
}

/// OI-245: the add-bookmark dialog with its name field focused.
pub fn scene_bookmark_add(state: &mut WindowState) {
    seed_bookmark_scene(state);
    let mut tx = Tx::default();
    state.open_bookmark_dialog(crate::window::BookmarkAction::Add, &mut tx);
    state.bookmark_name.replace_text("Section note");
    state.ui.notice = None;
}

/// H-06: a warning with its action over the reader, stacked above the reading
/// find bar at the top centre of the pane. The headless snapshot and tree show
/// the card, its icon, its action, its dismiss × and the two live regions.
pub fn scene_notice_stack(state: &mut WindowState) {
    scene_reader(state);
    state.show_reader_find("native");
    state.show_notice(
        lmdv_i18n::t!("msg.notMarkdown", "name" => "diagram.svg").to_owned(),
        NoticeKind::Warning,
        Some(crate::window::NoticeAction::ShowInFolder(std::path::PathBuf::from("/tmp"))),
        600.0,
    );
}

/// The reader with a `--line` flash painted on one line, for the headless
/// snapshot of the [`HighlightKind::Line`](lmdv_render::HighlightKind) paint.
pub fn scene_reader_line(state: &mut WindowState) {
    scene_reader(state);
    let Some(tab) = state.active_tab() else { return };
    let Some(model) = tab.view.reader.clone() else { return };
    let line = 4.min(model.line_count().max(1));
    let Some(range) = reader::line_range(&model, line) else { return };
    if let Some(doc) = tab.document_id() {
        state.reading.line_flash = Some(crate::reading::LineFlash { doc, line, range, until: f64::INFINITY });
    }
}

/// The reader scrolled into a long page: the 2-point progress hairline is part
/// way across the top of the content pane (R-03).
pub fn scene_reader_progress(state: &mut WindowState) {
    scene_reader(state);
    // A raw offset, through the same restore path a remembered position uses, so
    // the scroll viewport really moves and reports its own offset.
    state.begin_restore(&ScrollAnchor { id: String::new(), offset: 1500.0 });
}

/// The reader past a section's heading, outline closed: the section line names
/// the path at the top of the article (O-07–O-10).
pub fn scene_reader_section(state: &mut WindowState) {
    scene_reader(state);
    let Some(model) = state.active_tab().and_then(|tab| tab.view.reader.clone()) else { return };
    let Some(heading) = model.headings.get(2) else { return };
    state.begin_restore(&ScrollAnchor { id: heading.id.clone(), offset: 300.0 });
}

/// The reader with the outline open: thirteen headings and the filter field.
pub fn scene_reader_outline(state: &mut WindowState) {
    state.reset_to_start_page();
    state.open_synthetic("The quiet page", READER_MARKDOWN);
    state.left.set_open(false);
    state.right.set_open(true);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = false;
    }
    state.outline_filter.replace_text("");
    state.ui.notice = None;
    state.ui.help = None;
}

/// A page with headings, prose, a list, a quote, code and a table, for the
/// `reader` and `reader-outline` scenes.
pub const READER_MARKDOWN: &str = r#"# The quiet page

A native Markdown reader should disappear while you read. This page is parsed
by `lmdv-md` on a background job and drawn by `lmdv-render`: the same pipeline
that renders every file the reader opens.

## What this page shows

- headings one to four, with their levels kept for the outline
- paragraphs, lists and quotes
- fenced code and a GFM table
- math, callouts, footnotes and a remembered reading position

Task checkboxes render in the viewer; ticking them writes the file once the
editor slice lands.

- [x] Parse the document without blocking the frame
- [x] Draw formulas with `lmdv-math`
- [ ] Make task ticks live in the viewer

### A first section

The reading column is 760 points wide, with generous side padding. Long lines
wrap at the column, not at the window. Inline math such as $E = mc^2$ sits in
the line, and a display formula gets its own centred row:

$$
\int_{-\infty}^{\infty} e^{-x^2}\,dx = \sqrt{\pi}
$$

#### A fourth-level heading

Fourth-level headings are the deepest the outline lists (O-01).

> [!NOTE]
> The outline is a map of the page, not a second table of contents.

A footnote reference follows this sentence.[^reader]

```rust
fn main() {
    println!("the reader is native");
}
```

## A table

| Surface | State |
| --- | --- |
| Parser | `lmdv-md` |
| Renderer | `lmdv-render` |
| Editor | P3 |

### Another nested section

A table keeps its header while the page scrolls.

## Reading positions

The viewport remembers where you stopped. Switching tabs keeps each document's
place, and reopening a file returns to it.

### What comes next

1. editing, save and drafts
2. multi-window and session restore
3. export and the remaining parity extras

[^reader]: Footnotes are collected at the end with their backlinks.

## Seven

A seventh section.

### Seven point one

A nested section.

## Eight

An eighth section.

## Nine

A ninth section.

## Ten

A tenth section closes the page.
"#;

/// The three synthetic documents' source.
pub const WELCOME_MARKDOWN: &str = r#"# Welcome to lmdv

A native Markdown viewer for Linux, built with Rune.

## What works now

- one tab per document per window
- the process-wide document registry
- generation-guarded background loading
- parsed Markdown with tables, math, callouts, footnotes and a `[TOC]`
- an outline, `--line` jumps and remembered reading positions

## What comes next

1. editing, save and drafts (P3)
2. multi-window and session restore (P4)
3. export, the file browser and the remaining parity extras

> This page is parsed by `lmdv-md` and drawn by `lmdv-render`, the same pipeline
> every opened file uses.
"#;

/// A second synthetic document.
pub const READING_MARKDOWN: &str = r#"# Reading notes

## A quiet page

The viewer should disappear while you read. Type is shaped once, tables keep
their header, and long notes never block the frame.

| Surface | State |
| --- | --- |
| Viewer | P2 rendered |
| Renderer | `lmdv-render` |
| Editor | P3 |

Inline math such as $E = mc^2$ and fenced code are drawn by the same pipeline
as every other block.
"#;

/// A third synthetic document.
pub const EDITING_MARKDOWN: &str = r#"# A note being edited

Checkboxes stay live in the viewer, and saving is always explicit.

- [x] Keep the buffer LF-normalized
- [ ] Write a draft one second after typing
- [ ] Ask before overwriting a changed file

```rust
let text = document.snapshot();
```
"#;

/// The reader with the Share menu open (X-01): six items in the original's
/// order and the H1 page-break checkbox, with rich copy enabled (X-02).
pub fn scene_share(state: &mut WindowState) {
    state.reset_to_start_page();
    state.open_synthetic("Sharing notes", EDITOR_MARKDOWN);
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.sync_outline();
    state.open_share_menu();
    state.ui.notice = None;
    state.ui.help = None;
}

/// Edit mode on a synthetic document, with the split and no dialogs.
pub fn scene_editor(state: &mut WindowState) {
    state.reset_to_start_page();
    state.open_synthetic("Editing notes", EDITOR_MARKDOWN);
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.sync_outline();
    let mut tx = Tx::default();
    state.enter_editor(None, &mut tx);
    state.open_find(true, &mut tx);
    state.set_find_query("source");
    state.set_find_replace("buffer");
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-248: edit mode with `[[re` typed and the wiki-link autocomplete popup
/// open over the cached folder listing.
pub fn scene_editor_wiki(state: &mut WindowState) {
    state.reset_to_start_page();
    state.open_synthetic("Wiki note", "# Wiki note\n\nSee ");
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.sync_outline();
    let root = std::path::PathBuf::from("/docs");
    state.browser.root = Some(root.clone());
    state.browser.listing = Some(lmdv_io::tree::TreeListing {
        root: root.clone(),
        name: "docs".to_owned(),
        rows: vec![
            lmdv_io::tree::TreeEntry {
                path: root.join("README.md"),
                name: "README.md".to_owned(),
                depth: 0,
                dir: false,
            },
            lmdv_io::tree::TreeEntry {
                path: root.join("reading-list.md"),
                name: "reading-list.md".to_owned(),
                depth: 0,
                dir: false,
            },
            lmdv_io::tree::TreeEntry { path: root.join("notes.md"), name: "notes.md".to_owned(), depth: 0, dir: false },
            lmdv_io::tree::TreeEntry {
                path: root.join("project-notes.md"),
                name: "project-notes.md".to_owned(),
                depth: 0,
                dir: false,
            },
        ],
    });
    let mut tx = Tx::default();
    state.enter_editor(None, &mut tx);
    let len = state.active_tab().and_then(|tab| tab.view.editor.as_ref()).map_or(0, |editor| editor.text().len());
    {
        let edit = state.active_editor_edit();
        edit.set_caret(len);
        edit.insert("[[re");
    }
    state.editor_changed();
    state.ui.notice = None;
    state.ui.help = None;
}

/// OI-247: edit mode after text transforms (title case, task toggle, list
/// renumbering), so the tree and snapshot show the transformed source.
pub fn scene_editor_transforms(state: &mut WindowState) {
    state.reset_to_start_page();
    let source =
        "# Transform demo\n\nhello world\n\n- [ ] first task\n- [x] done task\n\n3. alpha\n7. beta\n9. gamma\n";
    state.open_synthetic("Transforms", source);
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.sync_outline();
    let mut tx = Tx::default();
    state.enter_editor(None, &mut tx);
    if let Some(tab) = state.active_tab_mut()
        && let Some(editor) = tab.view.editor.as_mut()
    {
        let text = editor.text().to_owned();
        if let Some(at) = text.find("hello world") {
            editor.set_selection(at..at + "hello world".len());
        }
    }
    state.apply_text_transform(crate::edit_ui::TextTransform::TitleCase);
    if let Some(tab) = state.active_tab_mut()
        && let Some(editor) = tab.view.editor.as_mut()
    {
        let text = editor.text().to_owned();
        if let Some(at) = text.find("- [ ] first task") {
            editor.set_selection(at..at + "- [ ] first task\n- [x] done task".len());
        }
    }
    state.apply_text_transform(crate::edit_ui::TextTransform::ToggleTask);
    if let Some(tab) = state.active_tab_mut()
        && let Some(editor) = tab.view.editor.as_mut()
    {
        let text = editor.text().to_owned();
        if let Some(at) = text.find("3. alpha") {
            editor.set_selection(at..at + "3. alpha\n7. beta\n9. gamma".len());
        }
    }
    state.apply_text_transform(crate::edit_ui::TextTransform::RenumberList);
    state.ui.notice = None;
    state.ui.help = None;
}

/// The editor in the sepia palette, for the project site and J-01 checks.
pub fn scene_editor_sepia(state: &mut WindowState) {
    scene_editor(state);
    state.scene_prefs(|prefs| prefs.theme = ThemePref::Sepia);
}

/// E-22: the format bar with its Insert menu open, next to the Tools trigger
/// and the plain “Type / for blocks” hint, for the headless snapshot and tree
/// gate.
pub fn scene_editor_menus(state: &mut WindowState) {
    state.reset_to_start_page();
    state.open_synthetic("Editing notes", EDITOR_MARKDOWN);
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.sync_outline();
    let mut tx = Tx::default();
    state.enter_editor(None, &mut tx);
    state.toggle_format_menu(crate::edit_ui::FormatMenu::Insert);
    state.ui.notice = None;
    state.ui.help = None;
}

/// Edit mode on a generated large document: above the 64 KiB threshold `Auto`
/// selects block mode, so the source pane is the virtualized block column and
/// the header shows “Block mode” and the block count.
pub fn scene_editor_block(state: &mut WindowState) {
    state.reset_to_start_page();
    let text = block_scene_markdown();
    state.open_synthetic("A long document", &text);
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.sync_outline();
    let mut tx = Tx::default();
    state.enter_editor(None, &mut tx);
    state.ui.notice = None;
    state.ui.help = None;
}

/// The editor at the largest reading size (E-37): 22 pt reads, so the source
/// field draws at 19.25 pt on a 30.8 pt line. The scene leaves edit mode on
/// and sets an in-memory preference, so the snapshot shows the metrics without
/// rewriting `prefs.json`.
pub fn scene_editor_size(state: &mut WindowState) {
    scene_editor(state);
    state.scene_prefs(|prefs| prefs.reader.size = 22);
}

/// The block scene's source: about 130 KB in 1,200 blank-line blocks, so the
/// editor's measured threshold crosses and several fields fit one screen.
pub fn block_scene_markdown() -> String {
    use std::fmt::Write as _;

    let mut text = String::from(
        "# A long document\n\nA generated document for the large-file block editor. Every section is one blank-line block.\n\n",
    );
    for index in 0..1_200 {
        let _ = write!(
            text,
            "## Section {index}\nParagraph {index} keeps the blank-line block layout true while typing in a generated long document.\n\n"
        );
    }
    text
}

/// The source edited by the `editor` scene: headings, prose, a task list, math,
/// code and a table so both panes have something real to draw.
pub const EDITOR_MARKDOWN: &str = r#"# Editing notes

The source pane on the left is the canonical buffer; the preview on the
right is parsed 200 ms after the last keystroke.

## What the editor keeps

- [x] LF in the buffer, CRLF on write
- [x] A draft one second after typing
- [ ] A save check that fades after 1.4 seconds

> [!TIP]
> Press `Ctrl+E` again to return to reading; unsaved changes ask first.

Inline math such as $a^2 + b^2 = c^2$ stays in the line.

```rust
fn save() {
    println!("explicit saves only");
}
```

| Surface | State |
| --- | --- |
| Source | `lmdv-edit` |
| Preview | `lmdv-render` |
| Watcher | `lmdv-io` |

## A second section

Closing prose so the preview scrolls a little.
"#;

#[cfg(test)]
mod tests {
    use std::io::Write;

    use rune::ElementInfo;
    use tempfile::{NamedTempFile, TempDir};

    use super::*;
    use crate::test_support;

    fn window(temp: &TempDir) -> WindowState {
        WindowState::new(test_support::shared(temp))
    }

    /// Lays the state out headlessly and returns every element it drew.
    fn render(state: WindowState) -> Vec<ElementInfo> {
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.elements()
    }

    /// Polls until the active tab has a model, or fails after five seconds.
    fn wait_for_reader(state: &mut WindowState) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.active_tab().is_none_or(|tab| tab.view.reader.is_none()) {
            assert!(std::time::Instant::now() < deadline, "the reader never received a model");
            let mut tx = Tx::default();
            state.poll(0.0, &mut tx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A ready document in the shared registry, so a drop never starts a load.
    fn ready_file(shared: &crate::shared::AppShared, path: &std::path::Path, text: &str) {
        let id = shared.docs_mut().allocate_id();
        let doc = std::rc::Rc::new(Document::ready(
            id,
            lmdv_core::DocumentKey::File(path.to_path_buf()),
            crate::window::title_for_path(path),
            lmdv_core::SourceBuffer::new(text),
        ));
        shared.docs_mut().insert_ready(doc);
    }

    /// The strip's tab slots in the order they draw: (`x`, label).
    fn tab_slots(elements: &[ElementInfo]) -> Vec<(f32, String)> {
        let mut slots: Vec<(f32, String)> = elements
            .iter()
            .filter(|element| element.key.as_deref().is_some_and(|key| key.starts_with("t-tab-")))
            .filter_map(|element| Some((element.rect[0], element.label.clone()?)))
            .collect();
        slots.sort_by(|left, right| left.0.total_cmp(&right.0));
        slots
    }

    fn has_key(elements: &[ElementInfo], key: &str) -> bool {
        elements.iter().any(|element| element.key.as_deref() == Some(key))
    }

    /// OI-221: the popup is pure text in the layer, so it never takes focus or
    /// the selection, and it disappears as soon as the selection clears.
    #[test]
    fn a_live_selection_draws_a_read_only_stats_popup_and_clears_with_it() {
        lmdv_i18n::with_locale("en", || {
            let temp = TempDir::new().unwrap();
            let mut state = window(&temp);
            let tab = state.open_synthetic("Notes", "# Notes\n");
            state.selection_stats =
                Some((tab, crate::reading_meta::SelectionStats::from_text("Hello, world\nsecond line")));
            // No real `Tx` selection backs this injected one; the scene flag
            // keeps the old fixed anchor so the card still draws for the test.
            state.selection_stats_scene = true;
            let elements = render(state);
            assert!(has_key(&elements, SELECTION_STATS_KEY), "the popup is drawn");
            assert!(
                elements.iter().any(|element| {
                    element.key.as_deref() == Some("selection-stats-line")
                        && element.text.as_deref()
                            == Some("Words: 4 \u{b7} Characters: 23 \u{b7} Lines: 2 \u{b7} Read: 1 min")
                }),
                "the four counts are on one line: {elements:#?}"
            );
            assert!(
                elements
                    .iter()
                    .filter(|element| element.key.as_deref().is_some_and(|key| key.starts_with("selection-stats")))
                    .all(|element| !element.focusable && !matches!(element.role, "button" | "textbox")),
                "nothing in the popup is focusable: {elements:#?}"
            );

            let mut state = window(&temp);
            let tab = state.open_synthetic("Notes", "# Notes\n");
            state.selection_stats = Some((tab, crate::reading_meta::SelectionStats::from_text("a word")));
            let mut tx = Tx::default();
            assert!(state.poll_selection_stats(&mut tx), "a cleared selection changes the view");
            assert_eq!(state.selection_stats, None);
            assert!(!has_key(&render(state), SELECTION_STATS_KEY), "the popup left with the selection");
        });
    }

    /// OI-221: a real Rune selection in the article drives the popup, and
    /// clearing it takes the popup away in the same poll.
    #[test]
    fn a_real_article_selection_drives_the_popup_and_clears_it() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Quiet", "# The quiet page\n\nSome words here.\n");
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.update(|_, tx| tx.select_text("h0", 0..14));
        runtime.frame(0.0);
        runtime.update(|state, tx| {
            state.poll_selection_stats(tx);
        });
        let stats = runtime.state.selection_stats.expect("the article selection was counted");
        assert_eq!(stats.1.words, 3, "the selected heading's three words");
        runtime.frame(0.0);
        assert!(has_key(&runtime.elements(), SELECTION_STATS_KEY));

        runtime.update(|_, tx| tx.clear_text_selection());
        runtime.frame(0.0);
        runtime.update(|state, tx| {
            state.poll_selection_stats(tx);
        });
        assert_eq!(runtime.state.selection_stats, None, "a cleared selection hides the popup");
        runtime.frame(0.0);
        assert!(
            runtime
                .elements()
                .iter()
                .all(|element| element.key.as_deref() != Some(SELECTION_STATS_KEY) || element.exiting),
            "the popup is gone (a fading exit is allowed)"
        );
    }

    /// OI-221: the same rule applies to the editor's own byte selection, which
    /// Rune keeps in `EditorSession` rather than in the article selection.
    #[test]
    fn a_real_source_selection_drives_the_popup_and_clears_it() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Source", "# A heading\n\nSome prose here.\n");
        let mut tx = Tx::default();
        assert!(state.enter_editor(None, &mut tx), "edit mode");
        state.active_tab_mut().expect("the tab").view.editor.as_mut().expect("the editor session").set_selection(2..11);
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.update(|state, tx| {
            state.poll_selection_stats(tx);
        });
        assert!(runtime.state.selection_stats.is_some(), "the source selection is counted");
        runtime.frame(0.0);
        assert!(has_key(&runtime.elements(), SELECTION_STATS_KEY));

        runtime.update(|state, tx| {
            state
                .active_tab_mut()
                .expect("the tab")
                .view
                .editor
                .as_mut()
                .expect("the editor session")
                .set_selection(0..0);
            state.poll_selection_stats(tx);
        });
        assert_eq!(runtime.state.selection_stats, None, "a collapsed source selection hides the popup");
        runtime.frame(0.0);
        assert!(
            runtime
                .elements()
                .iter()
                .all(|element| element.key.as_deref() != Some(SELECTION_STATS_KEY) || element.exiting),
            "the popup is gone (a fading exit is allowed)"
        );
    }

    /// OI-230: the layout→window transform is the identity at unity scale and
    /// maps a box through a scaled ancestor's origin and factor otherwise.
    #[test]
    fn a_selection_box_maps_through_an_ancestor_scale() {
        let box_ = [100.0, 200.0, 40.0, 20.0];
        assert_eq!(selection_box_to_window(box_, [0.0, 0.0], 1.0), box_);
        assert_eq!(selection_box_to_window(box_, [0.0, 0.0], 0.0), box_, "a bad scale falls back to identity");
        assert_eq!(
            selection_box_to_window(box_, [100.0, 100.0], 2.0),
            [100.0, 300.0, 80.0, 40.0],
            "p' = origin + 2*(p - origin); width and height double"
        );
    }

    /// OI-230: the anchor lives at the selected glyphs, so selecting a
    /// different line moves it. Two real Rune selections in two headings give
    /// two distinct anchor boxes.
    #[test]
    fn the_stats_anchor_moves_with_two_different_selections() {
        lmdv_i18n::with_locale("en", || {
            let temp = TempDir::new().unwrap();
            fn anchor_for(temp: &TempDir, key: &str, end: usize) -> [f32; 4] {
                let mut state = window(temp);
                state.open_synthetic(
                    "Two headings",
                    "# First heading\n\nSome prose here.\n\n# Second heading\n\nMore prose here.\n",
                );
                let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
                runtime.frame(0.0);
                runtime.update(|_, tx| tx.select_text(key, 0..end));
                runtime.frame(0.0);
                runtime.update(|state, tx| {
                    state.poll_selection_stats(tx);
                });
                runtime.frame(0.0);
                assert!(runtime.state.selection_stats.is_some(), "the selection is counted");
                runtime
                    .elements()
                    .into_iter()
                    .find(|element| element.key.as_deref() == Some(SELECTION_STATS_ANCHOR))
                    .expect("the hidden stats anchor is a real element in the headless view tree")
                    .rect
            }

            let first = anchor_for(&temp, "h0", 5);
            let second = anchor_for(&temp, "h1", 9);
            assert_ne!(first, second, "the anchor followed the selection: {first:?} -> {second:?}");
            assert!(first[1] < second[1], "the second heading is lower in the article: {first:?} -> {second:?}");
            assert!(first[2] == 0.0 && first[3] == 0.0, "the anchor is a zero-size point");
        });
    }

    /// OI-230: while a press is making the selection the popup waits for the
    /// release, then reappears at the same glyphs.
    #[test]
    fn a_drag_hides_the_stats_popup_until_release() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Quiet", "# The quiet page\n\nSome words here.\n");
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.update(|_, tx| tx.select_text("h0", 0..14));
        runtime.frame(0.0);
        runtime.update(|state, tx| {
            state.poll_selection_stats(tx);
        });
        runtime.frame(0.0);
        assert!(runtime.state.selection_stats.is_some());
        assert!(
            runtime.elements().iter().any(|element| element.key.as_deref() == Some(SELECTION_STATS_ANCHOR)),
            "the released selection shows the anchor"
        );

        runtime.update(|state, _| state.selection_stats_dragging = true);
        runtime.frame(0.0);
        assert!(
            runtime.elements().iter().all(|element| element.key.as_deref() != Some(SELECTION_STATS_ANCHOR)),
            "a drag in progress hides the anchor"
        );

        runtime.update(|state, _| state.selection_stats_dragging = false);
        runtime.frame(0.0);
        assert!(
            runtime.elements().iter().any(|element| element.key.as_deref() == Some(SELECTION_STATS_ANCHOR)),
            "the release brings it back"
        );
    }

    /// Renders presentation slide `index` of `source` and returns only the
    /// dialog's own subtree (the article behind the modal stays in the tree).
    fn presentation_slide_elements(source: &str, index: usize) -> Vec<ElementInfo> {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let tab_id = state.open_synthetic("Slides", source);
        let (doc_id, model) = state
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .and_then(|tab| Some((tab.document_id()?, tab.view.reader.clone()?)))
            .expect("the synthetic document parsed synchronously");
        let slides = crate::presentation::split(&model);
        state.presentation =
            crate::window::PresentationState { open: true, slides, index, doc: Some(doc_id), opener: None };
        let elements = render(state);
        let dialog_path = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(PRESENTATION_KEY))
            .expect("the presentation dialog is drawn")
            .path
            .clone();
        elements.into_iter().filter(|element| element.path.starts_with(&dialog_path)).collect()
    }

    fn slide_has_text(slide: &[ElementInfo], needle: &str) -> bool {
        slide.iter().any(|element| element.text.as_deref().is_some_and(|text| text.contains(needle)))
    }

    #[test]
    fn a_presentation_draws_a_modal_slide_and_its_source_action() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_presentation(&mut state);
        let elements = render(state);
        assert!(has_key(&elements, PRESENTATION_KEY), "the full-window dialog is drawn");
        assert!(has_key(&elements, PRESENTATION_SLIDE_KEY), "the current slide is drawn");
        assert!(has_key(&elements, PRESENTATION_SOURCE_KEY), "the source action is drawn");
        let dialog = elements.iter().find(|element| element.key.as_deref() == Some(PRESENTATION_KEY)).unwrap();
        assert_eq!(dialog.role, "dialog");
    }

    #[test]
    fn a_presentation_renders_markdown_blocks_not_raw_source() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_presentation(&mut state);
        let elements = render(state);

        // OI-218: the slide body is drawn by lmdv-render, so its heading, table
        // and code carry the same roles as the reader instead of being one
        // plain source-text element.
        let headings: Vec<&ElementInfo> = elements.iter().filter(|element| element.role == "heading").collect();
        assert!(
            headings.iter().any(|heading| heading.text.as_deref() == Some("The quiet page")),
            "the slide's h1 renders as a heading"
        );
        assert!(elements.iter().any(|element| element.role == "table"), "a GFM table renders in the slide");
        assert!(elements.iter().any(|element| element.role == "code"), "fenced code renders in the slide");
        assert!(elements.iter().any(|element| element.role == "math"), "display math renders in the slide");
        assert!(
            !elements.iter().any(|element| element.text.as_deref().is_some_and(|text| text.contains("```rust"))),
            "no raw Markdown fence is dumped as slide text"
        );
    }

    #[test]
    fn a_presentation_resolves_a_footnote_defined_on_another_slide() {
        lmdv_i18n::with_locale("en", || {
            let temp = TempDir::new().unwrap();
            let mut state = window(&temp);
            let source = concat!(
                "# Slide one\n\n",
                "A claim with a note.[^shared]\n\n",
                "---\n\n",
                "# Slide two\n\n",
                "Slide two prose.[^shared]\n\n",
                "[^shared]: The resolved note text.\n",
            );
            let tab_id = state.open_synthetic("Slides", source);
            let (doc_id, model) = state
                .tabs
                .iter()
                .find(|tab| tab.id == tab_id)
                .and_then(|tab| Some((tab.document_id()?, tab.view.reader.clone()?)))
                .expect("the synthetic document parsed synchronously");
            let slides = crate::presentation::split(&model);
            assert_eq!(slides.len(), 2, "the rule separates the two slides");
            state.presentation =
                crate::window::PresentationState { open: true, slides, index: 0, doc: Some(doc_id), opener: None };
            let elements = render(state);

            assert!(has_key(&elements, PRESENTATION_KEY), "the slide dialog is drawn");
            // The article behind the modal is still in the tree, so scope every
            // assertion to the dialog's own subtree by its element path.
            let dialog_path = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(PRESENTATION_KEY))
                .expect("the dialog")
                .path
                .clone();
            let slide: Vec<&ElementInfo> =
                elements.iter().filter(|element| element.path.starts_with(&dialog_path)).collect();
            assert!(
                slide.iter().any(|element| element.key.as_deref() == Some("fn-shared")),
                "the footnote entry is drawn from the full model"
            );
            assert!(
                slide
                    .iter()
                    .any(|element| element.text.as_deref().is_some_and(|text| text.contains("The resolved note text"))),
                "the definition on slide two resolves while slide one is shown"
            );
            assert!(
                !slide
                    .iter()
                    .any(|element| element.text.as_deref().is_some_and(|text| text.contains("Slide two prose"))),
                "only the current slide's blocks are drawn"
            );

            // Headless proof: the same element tree that `--tree` serializes.
            let dir = std::path::Path::new("/tmp/opencode/oi-235");
            std::fs::create_dir_all(dir).unwrap();
            let describe = |element: &ElementInfo| {
                serde_json::json!({
                    "key": element.key,
                    "role": element.role,
                    "label": element.label,
                    "text": element.text,
                    "rect": element.rect,
                })
            };
            let proof = serde_json::json!({
                "case": "reference on slide 1, definition on slide 2",
                "slide": 1,
                "slides": 2,
                "footnote_entry_drawn": true,
                "definition_text_drawn": true,
                "slide_elements": slide.iter().map(|element| describe(element)).collect::<Vec<_>>(),
            });
            let mut file = std::fs::File::create(dir.join("tree.json")).unwrap();
            serde_json::to_writer_pretty(&mut file, &proof).unwrap();
            let _ = file.flush();
            let mut note = std::fs::File::create(dir.join("PROOF.md")).unwrap();
            writeln!(note, "# OI-235 proof").unwrap();
            writeln!(note, "- Case: footnote reference on slide 1, definition on slide 2.").unwrap();
            writeln!(note, "- `fn-shared` entry drawn from the full model: yes.").unwrap();
            writeln!(note, "- Resolved text drawn: \"The resolved note text.\"").unwrap();
            writeln!(note, "- Slide 2's own blocks are not drawn on slide 1.").unwrap();
            note.flush().unwrap();
        });
    }

    #[test]
    fn a_presentation_still_caps_the_blocks_it_draws() {
        let mut source = String::from("# Big\n\n");
        for index in 0..600 {
            source.push_str(&format!("Paragraph {index} with enough text to fill some bytes.\n\n"));
        }
        let doc = lmdv_md::parse(&source);
        let slides = crate::presentation::split(&doc);
        assert_eq!(slides.len(), 1, "no boundary: one slide");
        let range = presentation_block_range(&doc, &slides[0]);
        assert!(range.end < doc.blocks.len(), "the 24 KB cap narrows the drawn blocks");
        assert!(
            doc.block_spans[range.end].source.start >= slides[0].source.start + PRESENTATION_MAX_BYTES,
            "the first omitted block starts past the cap"
        );
    }

    #[test]
    fn a_presentation_shows_a_footnote_defined_on_the_same_slide() {
        lmdv_i18n::with_locale("en", || {
            let source = "# One\n\nA claim.[^same]\n\n[^same]: The same-slide note.\n";
            let slide = presentation_slide_elements(source, 0);
            assert!(has_key(&slide, "fn-same"), "the footnote entry is drawn");
            assert!(slide_has_text(&slide, "The same-slide note"), "its definition text is drawn");
            assert!(has_key(&slide, "fn:same"), "the inline reference links to the entry");
        });
    }

    #[test]
    fn a_presentation_resolves_a_footnote_defined_on_the_next_slide_and_hides_it_there() {
        lmdv_i18n::with_locale("en", || {
            let source = concat!(
                "# Slide one\n\nA claim with a note.[^shared]\n\n---\n\n",
                "# Slide two\n\nSlide two prose.\n\n[^shared]: The resolved note text.\n",
            );
            let one = presentation_slide_elements(source, 0);
            assert!(slide_has_text(&one, "A claim with a note"), "slide one prose renders");
            assert!(has_key(&one, "fn-shared"), "slide one draws the referenced entry");
            assert!(slide_has_text(&one, "The resolved note text"), "the definition on slide two resolves");
            assert!(!slide_has_text(&one, "Slide two prose"), "slide two's prose is not drawn");

            let two = presentation_slide_elements(source, 1);
            assert!(slide_has_text(&two, "Slide two prose"), "slide two prose renders");
            assert!(!has_key(&two, "fn-shared"), "slide two does not draw a note it never references");
            assert!(!slide_has_text(&two, "The resolved note text"), "nor its definition text");
            assert!(!has_key(&two, "footnotes"), "nor a footnote section");

            let keys = |slide: &[ElementInfo]| -> Vec<String> {
                slide.iter().filter_map(|element| element.key.clone()).collect()
            };
            let json = serde_json::json!({
                "case": "reference on slide 1, definition on slide 2, no reference on slide 2",
                "slide1_keys": keys(&one),
                "slide2_keys": keys(&two),
            });
            let dir = std::path::Path::new("/tmp/opencode/oi-242");
            std::fs::create_dir_all(dir).unwrap();
            let mut file = std::fs::File::create(dir.join("cross-slide.json")).unwrap();
            serde_json::to_writer_pretty(&mut file, &json).unwrap();
            let _ = file.flush();
        });
    }

    #[test]
    fn two_presentation_slides_each_show_only_their_own_footnote() {
        lmdv_i18n::with_locale("en", || {
            let source = concat!(
                "# One\n\nFirst claim.[^a]\n\n---\n\n",
                "# Two\n\nSecond claim.[^b]\n\n",
                "[^a]: Note A.\n[^b]: Note B.\n",
            );
            let one = presentation_slide_elements(source, 0);
            assert!(has_key(&one, "fn-a") && slide_has_text(&one, "Note A"));
            assert!(!has_key(&one, "fn-b"), "slide one does not show slide two's note");
            assert!(!slide_has_text(&one, "Note B"));

            let two = presentation_slide_elements(source, 1);
            assert!(has_key(&two, "fn-b") && slide_has_text(&two, "Note B"));
            assert!(!has_key(&two, "fn-a"), "slide two does not show slide one's note");
            assert!(!slide_has_text(&two, "Note A"));

            let footnote_keys = |slide: &[ElementInfo]| -> Vec<String> {
                slide
                    .iter()
                    .filter_map(|element| element.key.clone())
                    .filter(|key| key.starts_with("fn-") && key != "fn-")
                    .collect()
            };
            let json = serde_json::json!({
                "case": "two slides each with their own footnote",
                "slide1_footnotes": footnote_keys(&one),
                "slide2_footnotes": footnote_keys(&two),
            });
            let dir = std::path::Path::new("/tmp/opencode/oi-242");
            std::fs::create_dir_all(dir).unwrap();
            let mut file = std::fs::File::create(dir.join("two-slides.json")).unwrap();
            serde_json::to_writer_pretty(&mut file, &json).unwrap();
            let _ = file.flush();
        });
    }

    #[test]
    fn a_presentation_slide_with_no_footnote_references_shows_no_footnote_section() {
        lmdv_i18n::with_locale("en", || {
            let source =
                concat!("# One\n\nPlain prose.\n\n---\n\n", "# Two\n\nA claim.[^note]\n\n[^note]: The note text.\n",);
            let one = presentation_slide_elements(source, 0);
            assert!(slide_has_text(&one, "Plain prose"));
            assert!(!has_key(&one, "footnotes"), "no footnote section on a slide with no references");
            assert!(!has_key(&one, "fn-note"));
            assert!(!slide_has_text(&one, "The note text"), "no other slide's note is drawn");
        });
    }

    #[test]
    fn a_presentation_keeps_a_missing_footnote_definition_literal() {
        lmdv_i18n::with_locale("en", || {
            let source = concat!(
                "# One\n\nA claim.[^gone]\n\n---\n\n",
                "# Two\n\nA real note.[^ok]\n\n[^ok]: The real note.\n",
            );
            let one = presentation_slide_elements(source, 0);
            assert!(slide_has_text(&one, "[^gone]"), "an undefined reference stays literal");
            assert!(!has_key(&one, "fn-gone"), "no footnote entry is invented");
            assert!(!has_key(&one, "footnotes"), "the missing definition draws no footnote section");
            assert!(!slide_has_text(&one, "The real note"), "another slide's note is not shown");
        });
    }

    #[test]
    fn a_presentation_truncates_one_oversized_block_and_shows_a_localized_notice() {
        lmdv_i18n::with_locale("en", || {
            let source = format!("# Big\n\n{}TAILMARKER\n", "word ".repeat(7000));
            let slide = presentation_slide_elements(&source, 0);
            let notice = slide
                .iter()
                .find(|element| element.key.as_deref() == Some(PRESENTATION_TRUNCATED_KEY))
                .expect("the truncation notice is drawn");
            assert_eq!(notice.text.as_deref(), Some("Slide truncated at 24 KB."));
            let body = slide
                .iter()
                .filter_map(|element| element.text.as_deref())
                .find(|text| text.starts_with("word "))
                .expect("the oversized paragraph is drawn");
            assert!(!body.contains("TAILMARKER"), "content past the cap is not drawn");
            assert!(body.starts_with("word word"), "the beginning of the slide stays visible");
            assert!(body.len() <= PRESENTATION_MAX_BYTES, "drawn block text is bounded: {}", body.len());

            let json = serde_json::json!({
                "notice": notice.text,
                "drawn_bytes": body.len(),
                "cap_bytes": PRESENTATION_MAX_BYTES,
                "tail_drawn": body.contains("TAILMARKER"),
            });
            let dir = std::path::Path::new("/tmp/opencode/oi-243");
            std::fs::create_dir_all(dir).unwrap();
            let mut file = std::fs::File::create(dir.join("proof.json")).unwrap();
            serde_json::to_writer_pretty(&mut file, &json).unwrap();
            let _ = file.flush();
        });

        lmdv_i18n::with_locale("it", || {
            let source = format!("# Grande\n\n{}\n", "parola ".repeat(7000));
            let slide = presentation_slide_elements(&source, 0);
            let notice = slide
                .iter()
                .find(|element| element.key.as_deref() == Some(PRESENTATION_TRUNCATED_KEY))
                .expect("the truncation notice is drawn");
            assert_eq!(notice.text.as_deref(), Some("Diapositiva troncata a 24 KB."));
        });
    }

    #[test]
    fn a_presentation_without_truncation_has_no_truncation_notice() {
        lmdv_i18n::with_locale("en", || {
            let source = "# One\n\nShort slide.\n";
            let slide = presentation_slide_elements(source, 0);
            assert!(!has_key(&slide, PRESENTATION_TRUNCATED_KEY), "a small slide has no truncation notice");
        });
    }

    #[test]
    fn focus_mode_draws_two_dim_bands_that_are_not_focus_stops() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_focus_mode(&mut state);
        let elements = render(state);
        assert!(has_key(&elements, "focus-dim-0"), "the band above the caret is drawn");
        assert!(has_key(&elements, "focus-dim-1"), "the band below the caret is drawn");
        for band in
            elements.iter().filter(|element| element.key.as_deref().is_some_and(|key| key.starts_with("focus-dim-")))
        {
            assert!(!band.focusable, "the dim layer is decoration, not a Tab stop");
        }
    }

    #[test]
    fn an_image_dropped_on_the_source_copies_into_assets_and_inserts_the_link() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("drop-target.md");
        std::fs::write(&path, "Body\n").unwrap();
        let shared = test_support::shared(&temp);
        ready_file(&shared, &path, "Body\n");
        let mut state = WindowState::new(shared.clone());
        state.open_path(path.clone());
        wait_for_reader(&mut state);
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.poll = Some(|state: &mut WindowState, now, tx| state.poll(now, tx));
        runtime.frame(0.0);
        runtime.update(|state: &mut WindowState, tx: &mut Tx| {
            assert!(state.enter_editor(None, tx));
        });
        runtime.frame(0.0);
        runtime.frame(0.0);
        let (x, y) = runtime.find("editor-source").expect("the source field is drawn");

        let source = temp.path().join("shot.png");
        std::fs::write(&source, b"\x89PNG\r\n\x1a\n").unwrap();
        runtime.drag_files(vec![source.clone()], Some((x, y)));
        runtime.frame(0.016);
        runtime.drop_files(vec![source], Some((x, y)));
        // The asset store runs on a worker; let its completion land.
        for _ in 0..30 {
            runtime.frame(0.016);
            let ready = runtime
                .state
                .active_tab()
                .and_then(Tab::document)
                .is_some_and(|doc| doc.text().text().contains("assets/shot.png"));
            if ready {
                break;
            }
        }

        let text = runtime
            .state
            .active_tab()
            .and_then(Tab::document)
            .map(|doc| doc.text().text().to_owned())
            .expect("the document");
        assert!(text.contains("![](assets/shot.png)"), "E-36's link is inserted: {text:?}");
        assert!(temp.path().join("assets/shot.png").is_file(), "the picture is copied beside the document");
    }

    #[test]
    fn a_file_drag_shows_the_drop_card_and_leaving_takes_it_away() {
        let temp = TempDir::new().unwrap();
        let state = window(&temp);
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        assert!(!has_key(&runtime.elements(), DROP_CARD_KEY), "no card without a drag");

        runtime.drag_files(vec![temp.path().join("notes.md")], Some((420.0, 300.0)));
        runtime.frame(1.0 / 60.0);
        runtime.frame(2.0 / 60.0);
        let elements = runtime.elements();
        let card = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(DROP_CARD_KEY))
            .expect("the card follows the drag");
        assert!(!card.focusable, "the card is decoration, not a focus stop");
        assert!(
            elements.iter().any(|element| element.text.as_deref() == Some(lmdv_i18n::t!("drop.card"))),
            "the card is localized"
        );
        let tree = format!("{:?}", runtime.accessibility_json());
        assert!(!tree.contains(DROP_CARD_KEY), "the card is hidden from assistive clients");
        assert!(!tree.contains(lmdv_i18n::t!("drop.card")), "its words are not read either");

        runtime.drag_files_leave();
        // The card fades out as Rune unmounts it; the gate waits for the exit.
        for frame in 3..40 {
            runtime.frame(f64::from(frame) / 60.0);
        }
        assert!(!has_key(&runtime.elements(), DROP_CARD_KEY), "leaving the window removes it");
    }

    #[test]
    fn a_drop_opens_markdown_files_and_takes_the_card_away() {
        let temp = TempDir::new().unwrap();
        let shared = test_support::shared(&temp);
        let mut state = WindowState::new(shared.clone());
        scene_tabs(&mut state);
        let one = temp.path().join("dropped-one.md");
        let two = temp.path().join("dropped-two.markdown");
        ready_file(&shared, &one, "# One\n");
        ready_file(&shared, &two, "# Two\n");
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        assert_eq!(tab_slots(&runtime.elements()).len(), 3, "the tabs scene");

        runtime.drag_files(vec![one.clone(), two.clone()], Some((550.0, 420.0)));
        runtime.frame(2.0 / 60.0);
        runtime.frame(3.0 / 60.0);
        assert!(has_key(&runtime.elements(), DROP_CARD_KEY), "the drag shows the card");
        runtime.drop_files(vec![one, two], Some((550.0, 420.0)));
        // The card fades out as Rune unmounts it; the gate waits for the exit.
        for frame in 4..40 {
            runtime.frame(f64::from(frame) / 60.0);
        }
        let elements = runtime.elements();
        assert!(!has_key(&elements, DROP_CARD_KEY), "the drop removes the card");
        let labels: Vec<String> = tab_slots(&elements).into_iter().map(|(_, label)| label).collect();
        assert_eq!(
            labels,
            ["Welcome to lmdv", "Reading notes", "A note being edited", "dropped-one.md", "dropped-two.markdown"],
            "the first file opens in front and the rest join behind it"
        );
    }

    #[test]
    fn a_drop_on_the_strip_inserts_at_the_tab_under_the_pointer() {
        let temp = TempDir::new().unwrap();
        let shared = test_support::shared(&temp);
        let mut state = WindowState::new(shared.clone());
        scene_tabs(&mut state);
        let one = temp.path().join("first.md");
        let two = temp.path().join("second.md");
        ready_file(&shared, &one, "# First\n");
        ready_file(&shared, &two, "# Second\n");
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        runtime.frame(2.0 / 60.0);

        let slots: Vec<(f32, String)> = tab_slots(&runtime.elements());
        assert_eq!(slots.len(), 3, "the tabs scene");
        let second = runtime
            .elements()
            .into_iter()
            .filter(|element| element.key.as_deref().is_some_and(|key| key.starts_with("t-tab-")))
            .filter_map(|element| Some((element.rect, element.label.clone()?)))
            .find(|(_, label)| label == &slots[1].1)
            .expect("the second tab's rect");
        // The left half of the second tab, past its left edge and before its middle.
        let at = (second.0[0] + second.0[2] / 4.0, second.0[1] + second.0[3] / 2.0);

        runtime.drop_files(vec![one, two], Some(at));
        for frame in 3..40 {
            runtime.frame(f64::from(frame) / 60.0);
        }
        let labels: Vec<String> = tab_slots(&runtime.elements()).into_iter().map(|(_, label)| label).collect();
        assert_eq!(
            labels,
            ["Welcome to lmdv", "first.md", "second.md", "Reading notes", "A note being edited"],
            "the files take the drop index and the next ones"
        );
    }

    #[test]
    fn a_non_markdown_drop_opens_nothing_and_names_the_file() {
        let temp = TempDir::new().unwrap();
        let shared = test_support::shared(&temp);
        let mut state = WindowState::new(shared.clone());
        scene_tabs(&mut state);
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);

        runtime.drop_files(vec![temp.path().join("diagram.png")], Some((550.0, 420.0)));
        runtime.frame(2.0 / 60.0);
        let elements = runtime.elements();
        assert_eq!(tab_slots(&elements).len(), 3, "a picture opens no tab");
        assert!(
            elements.iter().any(|element| element.text.as_deref().is_some_and(|text| text.contains("diagram.png"))),
            "the notice says which file it refused"
        );
        assert!(!has_key(&elements, DROP_CARD_KEY), "a refused drag shows no drop card");
    }

    #[test]
    fn the_overflow_scene_opens_the_list_over_many_tabs() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tab_overflow(&mut state);
        assert_eq!(state.tabs().len(), 44);
        assert_eq!(state.active_index(), 1);
        assert!(state.tab_list_is_open());

        let mut runtime = rune::Runtime::new(state, view, (1280.0, 900.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        runtime.frame(2.0 / 60.0);
        let elements = runtime.elements();
        assert!(
            elements.iter().any(|element| element.key.as_deref() == Some(crate::tab_list::TAB_LIST_BUTTON_KEY)),
            "the crowded strip shows the ⌄ button"
        );
        let rows = elements
            .iter()
            .filter(|element| element.key.as_deref().is_some_and(|key| key.starts_with("tab-list-menu-item")))
            .count();
        assert_eq!(rows, 45, "forty-four tabs and New tab");
        assert!(
            elements.iter().any(|element| element.text.as_deref() == Some("\u{25cf}")),
            "the front tab is marked ●"
        );
    }

    #[test]
    fn the_start_scene_is_one_start_page_with_the_panes_closed() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.left.set_open(true);
        state.right.set_open(true);

        scene_start(&mut state);
        assert_eq!(state.tabs().len(), 1);
        assert!(state.active_tab().is_some_and(Tab::is_start));
        assert!(!state.left.is_open());
        assert!(!state.right.is_open());
    }

    #[test]
    fn the_tabs_scene_has_three_documents_and_no_start_page() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tabs(&mut state);

        assert_eq!(state.tabs().len(), 3);
        assert!(state.tabs().iter().all(|tab| !tab.is_start()));
        assert_eq!(state.active_index(), 1);
        assert_eq!(state.active_tab().map(Tab::title).as_deref(), Some("Reading notes"));
        assert!(state.left.is_open() && state.right.is_open());
        assert!(state.active_tab().and_then(Tab::document).is_some_and(|doc| {
            matches!(*doc.status.borrow(), DocStatus::Ready) && doc.text().text().contains("Reading notes")
        }));
    }

    #[test]
    fn the_tabs_scene_marks_pasted_tabs_with_the_clipboard_and_the_front_tab_saved() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tabs(&mut state);
        let ids: Vec<lmdv_core::TabId> = state.tabs().iter().map(|tab| tab.id).collect();
        let active = state.active_index();
        let elements = render(state);

        for (index, id) in ids.iter().enumerate() {
            let key = if index == active {
                format!("tab-saved-{}", tab_key(*id))
            } else {
                format!("tab-clipboard-{}", tab_key(*id))
            };
            assert!(has_key(&elements, &key), "tab {index} draws {key}");
        }
    }

    #[test]
    fn the_saved_check_leaves_the_strip_when_the_flash_expires() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tabs(&mut state);
        let active = state.active_tab().map(|tab| tab.id).expect("a front tab");
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.poll = Some(|state: &mut WindowState, now, tx| state.poll(now, tx));
        runtime.frame(0.0);
        assert!(has_key(&runtime.elements(), &format!("tab-saved-{}", tab_key(active))), "the check shows");

        runtime.frame(60.1);
        assert!(
            !has_key(&runtime.elements(), &format!("tab-saved-{}", tab_key(active))),
            "the flash's expiry returns the kind icon"
        );
        assert!(
            has_key(&runtime.elements(), &format!("tab-clipboard-{}", tab_key(active))),
            "the pasted tab's clipboard is back"
        );
    }

    #[test]
    fn a_crowded_strip_sizes_each_tab_to_the_measured_width() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        for index in 1..=6 {
            state.open_synthetic(&format!("Note {index}"), &format!("# Note {index}\n\nBody.\n"));
        }
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        let widths: Vec<f32> = runtime
            .elements()
            .into_iter()
            .filter(|element| element.key.as_deref().is_some_and(|key| key.starts_with("t-tab-")))
            .map(|element| element.rect[2])
            .collect();
        assert_eq!(widths.len(), 6, "six tabs");
        for width in widths {
            assert!(width < 224.0, "the strip gave the tabs a shared width below the maximum: {width}");
            assert!(width >= 28.0, "and never below the kit's minimum: {width}");
        }
    }

    #[test]
    fn the_help_scene_opens_the_dialog() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_help(&mut state);
        assert_eq!(state.help_view(), Some(HelpView::Shortcuts));
        assert_eq!(state.tabs().len(), 3);

        scene_help_full(&mut state);
        assert_eq!(state.help_view(), Some(HelpView::Full));
        assert_eq!(state.tabs().len(), 3);
    }

    /// OI-231: the compact `?` list draws the persisted chord, not the shipped
    /// default, so it agrees with the full Help tables and the palette.
    #[test]
    fn the_compact_help_shows_persisted_chord_overrides() {
        lmdv_i18n::with_locale("en", || {
            let temp = TempDir::new().unwrap();
            fn keycap_labels(element: &rune::ElementInfo) -> Option<String> {
                (element.role == "group").then(|| element.label.clone()).flatten()
            }

            let mut state = window(&temp);
            state.open_help(HelpView::Shortcuts);
            let default = render(state);
            assert!(
                default.iter().filter_map(keycap_labels).any(|label| label == "Ctrl S"),
                "the shipped Save cap is shown without overrides: {default:#?}"
            );

            let mut state = window(&temp);
            let mut overrides = lmdv_core::ShortcutOverrides::new();
            overrides.insert("file.save".into(), "Ctrl+Alt+S".into());
            assert!(state.shared().set_prefs(lmdv_core::Prefs { key_overrides: overrides, ..Default::default() }));
            state.open_help(HelpView::Shortcuts);
            let customized = render(state);
            let caps: Vec<String> = customized.iter().filter_map(keycap_labels).collect();
            assert!(caps.iter().any(|label| label == "Ctrl Alt S"), "the chosen Save cap is shown: {caps:?}");
            assert!(!caps.iter().any(|label| label == "Ctrl S"), "the old Save cap is gone: {caps:?}");
        });
    }

    #[test]
    fn the_preview_stops_at_the_line_cap() {
        assert!(WELCOME_MARKDOWN.lines().count() <= PREVIEW_MAX_LINES);
        assert!(READING_MARKDOWN.lines().count() <= PREVIEW_MAX_LINES);
        assert!(EDITING_MARKDOWN.lines().count() <= PREVIEW_MAX_LINES);
    }

    #[test]
    fn the_reader_scene_renders_heading_roles_and_text() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_reader(&mut state);

        let elements = render(state);
        let headings: Vec<&ElementInfo> =
            elements.iter().filter(|element| element.role == "heading" && element.level.is_some()).collect();
        assert!(headings.len() >= 13, "the fixture has thirteen headings, found {}", headings.len());
        assert!(
            headings.iter().any(|heading| heading.text.as_deref() == Some("The quiet page")),
            "the h1 text is in the tree"
        );
        assert!(headings.iter().any(|heading| heading.level == Some(4)), "h4 keeps its level");
        assert!(
            elements.iter().any(|element| element.role == "text"
                && element.text.as_deref().is_some_and(|t| t.contains("native Markdown reader"))),
            "paragraph text renders"
        );
        assert!(elements.iter().any(|element| element.role == "checkbox"), "task checkboxes render");
        assert!(elements.iter().any(|element| element.role == "note"), "the callout card renders");
        assert!(elements.iter().any(|element| element.role == "math"), "display math renders");
        assert!(
            elements.iter().any(|element| element.key.as_deref() == Some("fn-reader")),
            "the footnote entry renders"
        );
    }

    #[test]
    fn the_outline_scene_lists_headings_and_its_filter() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_reader_outline(&mut state);

        let elements = render(state);
        assert!(
            elements
                .iter()
                .any(|element| element.role == "textbox" && element.label.as_deref() == Some("Filter headings"))
        );
        // OI-017: the rows are buttons (the original draws `<button>`s).
        let rows: Vec<&ElementInfo> = elements
            .iter()
            .filter(|element| element.role == "button" && element.label.as_deref().is_some_and(|l| !l.is_empty()))
            .collect();
        assert!(
            rows.iter().any(|row| row.label.as_deref() == Some("What this page shows")),
            "the outline lists the h2 as a button: {rows:#?}"
        );
        assert!(rows.iter().any(|row| row.label.as_deref() == Some("A fourth-level heading")));
        assert!(rows.iter().any(|row| row.item_selected), "the first heading is active at the top");
    }

    #[test]
    fn a_restore_request_scrolls_the_article_viewport() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let long = state.open_synthetic("Long", READER_MARKDOWN);
        state.open_synthetic("Other", "# Other\n");
        assert!(state.activate_tab(long));
        state.begin_restore(&lmdv_core::ScrollAnchor { id: String::new(), offset: 420.0 });

        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.update(|state, tx| state.apply_pending_scroll(tx));
        runtime.frame(0.0);

        let article = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(reader::ARTICLE_KEY))
            .expect("the article column");
        assert!((article.scrolled[1] - 420.0).abs() < 2.0, "scrolled to {}", article.scrolled[1]);
    }

    #[test]
    fn recent_times_are_compact() {
        assert_eq!(relative_time(0, 10_000).as_deref(), None, "no timestamp means no age");
        assert_eq!(relative_time(1_000, 900).as_deref(), None, "a future timestamp is ignored");
        assert_eq!(relative_time(1_000, 31_000).as_deref(), Some("just now"));
        assert_eq!(relative_time(0, 0).as_deref(), None);
        assert_eq!(relative_time(1_000, 1_000 + 12 * 60_000).as_deref(), Some("12 min"));
        assert_eq!(relative_time(1_000, 1_000 + 3 * 3_600_000).as_deref(), Some("3 h"));
        // H-02: “yesterday”, then the localized short date.
        assert_eq!(relative_time(1_000, 1_000 + 30 * 3_600_000).as_deref(), Some("yesterday"));
        assert_eq!(relative_time(1_000, 1_000 + 8 * 86_400_000).as_deref(), Some("Jan 1, 1970"));
        assert_eq!(relative_time(1_000, 1_000 + 47 * 3_600_000).as_deref(), Some("yesterday"));
    }

    #[test]
    fn a_loaded_file_builds_the_reader_with_heading_text() {
        let temp = TempDir::new().unwrap();
        let mut file = NamedTempFile::new_in(temp.path()).unwrap();
        write!(file, "# Welcome\n\nA body paragraph.\n\n## Next section\n\nMore text.\n").unwrap();
        file.flush().unwrap();

        let shared = test_support::shared(&temp);
        let mut state = WindowState::new(shared);
        state.open_path(file.path().to_path_buf());
        wait_for_reader(&mut state);

        let tab = state.active_tab().expect("the file tab");
        let reader = tab.view.reader.as_ref().expect("the loaded reader");
        let headings: Vec<_> = reader.headings.iter().map(|heading| heading.text.as_str()).collect();
        assert_eq!(headings, vec!["Welcome", "Next section"]);
        assert_eq!(
            state.tab(tab.id).map(|tab| tab.full_title()).as_deref(),
            Some(file.path().file_name().unwrap().to_string_lossy().as_ref())
        );
    }

    #[test]
    fn a_render_failure_keeps_the_source_preview() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Too large", "small enough");
        if let Some(tab) = state.active_tab_mut() {
            tab.view.reader = None;
            tab.view.reader_revision = None;
            tab.view.reader_error = Some("This document is too large to render.".to_owned());
        }
        let elements = render(state);
        assert!(
            elements.iter().any(|element| element.role == "text" && element.text.as_deref() == Some("small enough"))
        );
        assert!(
            elements.iter().any(|element| element.role == "text"
                && element.text.as_deref().is_some_and(|t| t.contains("Source preview")))
        );
        assert!(elements.iter().any(|element| element.key.as_deref() == Some("document-note")));
    }

    #[test]
    fn a_pending_first_parse_shows_a_placeholder_not_the_source() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Note", "# A heading\n\nBody\n");
        if let Some(tab) = state.active_tab_mut() {
            tab.view.reader = None;
            tab.view.reader_revision = None;
            tab.view.reader_error = None;
        }
        let elements = render(state);
        assert!(elements.iter().any(|element| element.key.as_deref() == Some("document-status")));
        assert!(!elements.iter().any(|element| element.key.as_deref() == Some("document-lines")));
    }

    // ---- start page, notices and the keys overlay (H-01–H-07, A-03) ------

    /// One node of the accessibility JSON, by element key.
    fn a11y<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if node.get("key").and_then(|value| value.as_str()) == Some(key) {
            return Some(node);
        }
        node.get("children")?.as_array()?.iter().find_map(|child| a11y(child, key))
    }

    fn a11y_states(node: &serde_json::Value) -> Vec<&str> {
        node.get("states")
            .and_then(|value| value.as_array())
            .map(|states| states.iter().filter_map(|state| state.as_str()).collect())
            .unwrap_or_default()
    }

    fn by_key<'a>(elements: &'a [ElementInfo], key: &str) -> &'a ElementInfo {
        elements
            .iter()
            .find(|element| element.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no element keyed {key}"))
    }

    #[test]
    fn the_start_page_shows_every_spec_element() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_start(&mut state);
        let elements = render(state);

        // H-01: title, lead, both ways in, the recents list, the hints.
        assert_eq!(by_key(&elements, "empty-title").text.as_deref(), Some("No document open"));
        assert_eq!(by_key(&elements, "empty-lead").text.as_deref(), Some("Drop a Markdown file here, or"));
        assert_eq!(by_key(&elements, "open-file").role, "button");
        assert_eq!(by_key(&elements, "paste-clipboard").role, "button");
        assert!(
            elements.iter().any(|element| element.text.as_deref() == Some(lmdv_i18n::t!("empty.paste"))),
            "the clipboard button is named"
        );
        assert!(has_key(&elements, "start-page-scroll"), "a long page scrolls");

        // H-03: the three tips, with their `<code>`/`<kbd>` styling flattened to text.
        for index in 1..=3 {
            assert!(has_key(&elements, &format!("start-tip-{index}")), "tip {index}");
        }
        assert!(
            elements.iter().any(|element| element.key.as_deref() == Some("start-tip-1")
                && element.text.as_deref().is_some_and(|text| text.contains(".md"))),
            "the first tip names the extension"
        );
        assert!(
            elements.iter().any(|element| element.key.as_deref() == Some("start-tip-3")
                && element.text.as_deref().is_some_and(|text| text.contains("Ctrl+O"))),
            "the third tip carries its key caps"
        );

        // H-13: the version, and H-01's F1/? hint.
        let version = lmdv_i18n::format(lmdv_i18n::key("start.version"), &[("version", &env!("CARGO_PKG_VERSION"))]);
        assert_eq!(by_key(&elements, "start-version").text.as_deref(), Some(version.as_str()));
        assert!(
            by_key(&elements, "start-hint").text.as_deref().is_some_and(|text| text.contains("F1")),
            "the hint names F1"
        );

        // H-02: recents with Clear, a folder and an age.
        assert!(has_key(&elements, "recents-title"));
        assert!(has_key(&elements, "recents-clear"));
        assert_eq!(by_key(&elements, "recent-0").role, "button");
        assert!(
            elements.iter().any(|element| element.text.as_deref() == Some("3 min")),
            "the newest recent shows its age"
        );
        assert!(
            elements.iter().any(|element| element.text.as_deref() == Some("yesterday")),
            "a day-old recent says yesterday"
        );
    }

    #[test]
    fn an_empty_start_page_says_there_are_no_recents() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_start(&mut state);
        state.shared().preview_recents(std::iter::empty());
        let elements = render(state);
        assert!(has_key(&elements, "recents-empty"));
        assert!(!has_key(&elements, "recents-clear"), "nothing to clear");
        assert!(!has_key(&elements, "recent-0"));
    }

    #[test]
    fn clear_empties_the_recents_and_the_page_says_so() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_start(&mut state);
        assert_eq!(state.shared().recents().len(), 4);
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        let rect = by_key(&runtime.elements(), "recents-clear").rect;
        let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);

        assert!(runtime.state.shared().recents().is_empty(), "H-02: Clear empties the list");
        // The rows and the Clear control leave with the list; the elements list
        // keeps exiting nodes for a few frames, so wait for them to be gone.
        for frame in 2..40 {
            runtime.frame(f64::from(frame) / 60.0);
        }
        let elements = runtime.elements();
        assert!(has_key(&elements, "recents-empty"), "the page says there are none");
        assert!(!has_key(&elements, "recents-clear"), "the Clear control goes with the rows");
        assert!(!has_key(&elements, "recent-0"));
    }

    #[test]
    fn a_middle_click_on_a_recent_opens_it_in_a_background_tab() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_start(&mut state);
        let path = temp.path().join("background-notes.md");
        std::fs::write(&path, "# Background notes\n").unwrap();
        let now = crate::shared::unix_millis();
        state.shared().preview_recents([(path, now)]);

        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        let (x, y) = runtime.find("recent-0").expect("the recent row");
        runtime.button_down(x, y, PointerButton::Middle);
        runtime.button_up(x, y, PointerButton::Middle);
        runtime.frame(1.0 / 60.0);

        let state = &runtime.state;
        assert_eq!(state.tabs().len(), 2, "the file opened behind the start page");
        assert!(state.active_tab().is_some_and(Tab::is_start), "the start page stayed in front");
        assert_eq!(state.tabs()[1].full_title(), "background-notes.md");
    }

    #[test]
    fn a_notice_carries_its_kind_icon_and_colour() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        let kit = crate::appearance::palette(state.shared().prefs().theme, true);
        state.notice_kind("Could not save the document.", NoticeKind::Error);
        let elements = render(state);
        assert_eq!(by_key(&elements, "notice").fill, kit.c.danger.bg, "the error bar is the danger tint");
        assert!(has_key(&elements, "notice-icon"), "H-06: the kind draws its icon");
        assert_eq!(by_key(&elements, "notice-text").role, "alert", "H-07: errors are alerts");

        let mut state = window(&temp);
        state.notice_kind("The file is large.", NoticeKind::Warning);
        let elements = render(state);
        assert_eq!(by_key(&elements, "notice").fill, kit.c.warning.bg, "the warning bar is the warning tint");
        assert_eq!(by_key(&elements, "notice-text").role, "status");

        let mut state = window(&temp);
        // The save's own words are a success without the caller naming a kind.
        state.notice(lmdv_i18n::t!("msg.saved"));
        assert_eq!(state.ui.notice.as_ref().expect("the notice").kind, NoticeKind::Success);
        let elements = render(state);
        assert_eq!(by_key(&elements, "notice").fill, kit.c.success.bg, "the saved bar is the success tint");
    }

    #[test]
    fn the_notice_bar_is_a_live_region_and_a_repeat_changes_its_words() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        // A start-page window has no document, so the notice is the only subject.
        state.notice("Path copied to the clipboard.");
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();
        let status = a11y(&tree, "notice-text").expect("the notice text");
        assert_eq!(status.get("role").and_then(|value| value.as_str()), Some("status"));
        assert!(
            a11y_states(status).contains(&"live-polite"),
            "H-07: a non-error is a polite live region: {:?}",
            a11y_states(status)
        );
        assert_eq!(status.get("name").and_then(|value| value.as_str()), Some("Path copied to the clipboard."));

        // The same words twice: the second carries an invisible mark, so a reader
        // is told again (the clear-before-write rule).
        runtime.update(|state, _| state.notice("Path copied to the clipboard."));
        runtime.frame(1.0 / 60.0);
        let tree = runtime.accessibility_json();
        let second = a11y(&tree, "notice-text").and_then(|node| node.get("name")).and_then(|value| value.as_str());
        let second = second.expect("the repeat's words").to_owned();
        assert_ne!(second, "Path copied to the clipboard.", "the live text changed");
        assert_eq!(second.trim_end_matches('\u{200B}'), "Path copied to the clipboard.");

        // Errors are assertive alerts.
        runtime.update(|state, _| state.notice_kind("Could not save the document.", NoticeKind::Error));
        runtime.frame(2.0 / 60.0);
        let tree = runtime.accessibility_json();
        let alert = a11y(&tree, "notice-text").expect("the error");
        assert_eq!(alert.get("role").and_then(|value| value.as_str()), Some("alert"));
        assert!(a11y_states(alert).contains(&"live-assertive"));
    }

    #[test]
    fn the_find_bar_and_the_notice_bar_share_the_window_without_overlapping() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_editor(&mut state);
        state.notice_kind(lmdv_i18n::t!("msg.exportFailed", "err" => "disk full"), NoticeKind::Error);
        let elements = render(state);
        let find = by_key(&elements, "find-bar");
        let notice = by_key(&elements, "notice");
        assert!(find.rect[3] > 0.0 && notice.rect[3] > 0.0, "both bars draw");
        let [fx, fy, fw, fh] = find.rect;
        let [nx, ny, nw, nh] = notice.rect;
        let overlap = fx < nx + nw && nx < fx + fw && fy < ny + nh && ny < fy + fh;
        assert!(!overlap, "H-06: the find bar {find:?} and the notice {notice:?} never overlap");
    }

    /// H-06: the notice is the top centre of the content pane — kind icon and
    /// colour, optional action, dismiss ×, polite live region — and it stacks
    /// above the reader's floating find bar without either covering the other.
    #[test]
    fn the_notice_floats_at_the_pane_top_centre_and_stacks_above_the_reader_find_bar() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        state.open_synthetic("Notice", "# One\n\nSome text to find here.\n");
        state.show_reader_find("here");
        state.show_notice(
            lmdv_i18n::t!("msg.notMarkdown", "name" => "diagram.svg").to_owned(),
            NoticeKind::Warning,
            Some(crate::window::NoticeAction::ShowInFolder(std::path::PathBuf::from("/tmp"))),
            60.0,
        );
        let elements = render(state);
        let pane = by_key(&elements, "content-pane").rect;
        let notice = by_key(&elements, "notice").rect;
        let find = by_key(&elements, "reader-find-bar").rect;
        assert_eq!(by_key(&elements, "notice-text").role, "status", "a warning is a polite live region");
        assert!(has_key(&elements, "notice-icon"), "the kind draws its icon");
        assert!(has_key(&elements, "notice-action"), "the warning keeps its action");
        assert!(has_key(&elements, "dismiss-notice"), "and its dismiss ×");
        assert!(
            notice[0] >= pane[0] - 1.0 && notice[0] + notice[2] <= pane[0] + pane[2] + 1.0,
            "the notice stays inside the pane: notice {notice:?}, pane {pane:?}"
        );
        let notice_centre = notice[0] + notice[2] * 0.5;
        let pane_centre = pane[0] + pane[2] * 0.5;
        assert!(
            (notice_centre - pane_centre).abs() < 80.0,
            "the notice is centred over the pane: {notice_centre} vs {pane_centre}"
        );
        assert!(notice[1] - pane[1] < 80.0, "the notice is at the pane's top: {} below it", notice[1] - pane[1]);
        let [fx, fy, fw, fh] = find;
        let [nx, ny, nw, nh] = notice;
        assert!(
            !(fx < nx + nw && nx < fx + fw && fy < ny + nh && ny < fy + fh),
            "the notice {notice:?} and the find bar {find:?} never overlap"
        );
        assert!(find[1] >= notice[1] + notice[3], "the find bar stacks below the notice: {find:?} vs {notice:?}");

        // Without a notice the find bar keeps the pane's top on its own.
        let mut state = window(&temp);
        state.open_synthetic("Find", "# One\n\nSome text to find here.\n");
        state.show_reader_find("here");
        let elements = render(state);
        let pane = by_key(&elements, "content-pane").rect;
        let find = by_key(&elements, "reader-find-bar").rect;
        assert!((find[1] - (pane[1] + 10.0)).abs() < 2.0, "the lone find bar sits at the pane's top: {find:?}");
    }

    #[test]
    fn the_keys_overlay_has_four_groups_in_order_with_localized_caps() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_help(&mut state);
        let elements = render(state);
        let order: Vec<f32> = ["help-reading-heading", "help-app-heading", "help-editing-heading", "help-tabs-heading"]
            .into_iter()
            .map(|key| by_key(&elements, key).rect[1])
            .collect();
        assert!(order[0] < order[1] && order[1] < order[2] && order[2] < order[3], "four groups in order: {order:?}");
        assert_eq!(by_key(&elements, "help-reading-heading").text.as_deref(), Some("Reading"));
        assert_eq!(by_key(&elements, "help-tabs-heading").text.as_deref(), Some("Tabs"));
        // H-05: Space paging is listed, even though no handler spells it.
        assert!(
            elements.iter().any(|element| element.key.as_deref() == Some("help-reading-1")),
            "the page row is there"
        );
        assert!(
            elements.iter().any(|element| element.role == "group" && element.label.as_deref() == Some("Shift Space")),
            "the page row's caps are Shift and Space: {:?}",
            elements.iter().filter_map(|element| element.label.clone()).collect::<Vec<_>>()
        );
        assert_eq!(by_key(&elements, "help-dialog").role, "dialog");
    }

    // ---- A-03's tree assertion -------------------------------------------

    #[test]
    fn a_toolbar_control_exposes_its_name_and_keyboard_shortcut() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_reader(&mut state);
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();

        let open = a11y(&tree, "open-file-toolbar").expect("the toolbar's open button");
        assert_eq!(open.get("role").and_then(|value| value.as_str()), Some("button"));
        assert_eq!(
            open.get("name").and_then(|value| value.as_str()),
            Some("Open file…"),
            "the name is the localized label without the chord"
        );
        assert_eq!(
            open.get("shortcut").and_then(|value| value.as_str()),
            Some("Ctrl+O"),
            "and the chord is aria-keyshortcuts"
        );

        // A toggle carries its shortcut too, and the chord stays out of its name.
        let outline = a11y(&tree, "toggle-outline").expect("the outline toggle");
        assert_eq!(outline.get("shortcut").and_then(|value| value.as_str()), Some("Ctrl+I"));
        assert_eq!(outline.get("name").and_then(|value| value.as_str()), Some("Toggle outline"));
    }

    // ---- W-10/T-34: toolbar order, controls and breakpoints ----------------

    #[test]
    fn toolbar_button_size_changes_rects_but_not_labels_or_order() {
        const BUTTONS: [&str; 10] = [
            "toggle-browser",
            "open-file-toolbar",
            "edit-toggle",
            "save-toolbar",
            crate::share::TOOLBAR_KEY,
            "reading-settings-toolbar",
            "pin-toggle",
            "help",
            "toggle-outline",
            crate::settings::SETTINGS_TOOLBAR,
        ];
        /// One setting's rects, accessible names and x positions, in button order.
        struct Look {
            rects: Vec<[f32; 4]>,
            names: Vec<String>,
            positions: Vec<f32>,
        }
        let temp = TempDir::new().unwrap();
        let mut seen: Vec<Look> = Vec::new();
        for (size, height) in
            [(ToolbarButtonSize::Small, 24.0), (ToolbarButtonSize::Regular, 28.0), (ToolbarButtonSize::Large, 36.0)]
        {
            let mut state = window(&temp);
            scene_reader(&mut state);
            state.set_toolbar_button_size(size);
            let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
            runtime.frame(0.0);
            runtime.frame(0.0);
            runtime.frame(0.0);
            let elements = runtime.elements();
            let tree = runtime.accessibility_json();
            assert_eq!(by_key(&elements, "toggle-browser").rect[3], height, "browser button at {size:?}");
            assert_eq!(by_key(&elements, "save-toolbar").rect[3], height, "Save at {size:?}");
            let rects = BUTTONS.iter().map(|key| by_key(&elements, key).rect).collect();
            let names = BUTTONS
                .iter()
                .map(|key| {
                    a11y(&tree, key)
                        .and_then(|node| node.get("name"))
                        .and_then(|name| name.as_str())
                        .unwrap_or_else(|| panic!("no accessible name for {key}"))
                        .to_owned()
                })
                .collect();
            let positions = BUTTONS.iter().map(|key| by_key(&elements, key).rect[0]).collect();
            seen.push(Look { rects, names, positions });
        }
        let (small, regular, large) = (&seen[0], &seen[1], &seen[2]);
        assert_ne!(small.rects, regular.rects, "Small and Regular measure differently");
        assert_ne!(regular.rects, large.rects, "Regular and Large measure differently");
        assert_ne!(small.rects, large.rects, "Small and Large measure differently");
        assert_eq!(small.names, regular.names, "resizing never renames a button");
        assert_eq!(regular.names, large.names, "resizing never renames a button");
        assert!(
            small.positions.windows(2).all(|pair| pair[0] < pair[1]),
            "the reader toolbar order: {:?}",
            small.positions
        );
        assert_eq!(small.positions.len(), regular.positions.len());
        assert_eq!(regular.positions.len(), large.positions.len());
        assert_eq!(small.names[3], "Save", "the text button keeps its name");
        assert_eq!(small.names[5], "Reading settings", "Aa keeps its accessible name");

        let mut state = window(&temp);
        scene_editor(&mut state);
        state.set_toolbar_button_size(ToolbarButtonSize::Large);
        let elements = render(state);
        assert_eq!(
            by_key(&elements, crate::edit_ui::PREVIEW_TOGGLE_KEY).rect[3],
            36.0,
            "the editor-only Preview button follows the setting too"
        );
    }

    fn toolbar_elements(temp: &TempDir, scene: fn(&mut WindowState), width: f32) -> Vec<ElementInfo> {
        let mut state = window(temp);
        scene(&mut state);
        let mut runtime = rune::Runtime::new(state, view, (width, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.frame(0.0);
        runtime.frame(0.0);
        runtime.elements()
    }

    #[test]
    fn the_toolbar_carries_save_and_aa_in_the_specified_order() {
        let temp = TempDir::new().unwrap();
        let elements = toolbar_elements(&temp, scene_reader, 1100.0);
        let x = |key: &str| by_key(&elements, key).rect[0];
        let order = [
            "toggle-browser",
            "open-file-toolbar",
            "edit-toggle",
            "save-toolbar",
            "toolbar-separator-1",
            crate::share::TOOLBAR_KEY,
            "reading-settings-toolbar",
            "pin-toggle",
            "toolbar-separator-2",
            "help",
            "toggle-outline",
            crate::settings::SETTINGS_TOOLBAR,
        ];
        let positions: Vec<f32> = order.iter().map(|key| x(key)).collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "W-10's order: {order:?} at {positions:?}");

        // The visible Aa keeps a localized accessible name, and Save keeps its chord.
        let tree = {
            let mut state = window(&temp);
            scene_reader(&mut state);
            let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
            runtime.frame(0.0);
            runtime.accessibility_json()
        };
        let save = a11y(&tree, "save-toolbar").expect("the save button");
        assert_eq!(save.get("name").and_then(|value| value.as_str()), Some("Save"));
        assert_eq!(save.get("shortcut").and_then(|value| value.as_str()), Some("Ctrl+S"));
        let aa = a11y(&tree, "reading-settings-toolbar").expect("the Aa button");
        assert_eq!(
            aa.get("name").and_then(|value| value.as_str()),
            Some("Reading settings"),
            "Aa's accessible name names the dialog"
        );

        // W-10's controls run the existing commands.
        let mut state = window(&temp);
        scene_reader(&mut state);
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.frame(0.0);
        let (x, y) = runtime.find("reading-settings-toolbar").expect("Aa");
        runtime.pointer_move(x, y);
        runtime.frame(0.0);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
        assert!(runtime.state.settings_is_open(), "Aa opens the reading settings");
    }

    #[test]
    fn the_toolbar_breaks_at_720_640_and_the_plus_at_560() {
        let temp = TempDir::new().unwrap();
        let wide = toolbar_elements(&temp, scene_reader, 1100.0);
        assert!(has_key(&wide, "toolbar-separator-1") && has_key(&wide, "toolbar-separator-2"));
        assert!(
            !wide.iter().any(|element| element.path.contains("/toolbar/") && element.key.as_deref() == Some("title")),
            "the toolbar no longer repeats the document title"
        );
        assert!(
            wide.iter().any(|element| element.path.contains("/toolbar/") && element.text.as_deref() == Some("lmdv")),
            "the toolbar keeps the lmdv wordmark"
        );
        assert!(has_key(&wide, "window-title"), "the document title lives in the titlebar");

        // Under 720 points the separators go; Open and Help stay until 640.
        let mid = toolbar_elements(&temp, scene_reader, 700.0);
        assert!(!has_key(&mid, "toolbar-separator-1"), "no separator under 720");
        assert!(!has_key(&mid, "toolbar-separator-2"));
        assert!(has_key(&mid, "open-file-toolbar"), "Open stays above 640");
        assert!(has_key(&mid, "help"));
        assert!(
            !mid.iter().any(|element| element.path.contains("/toolbar/") && element.key.as_deref() == Some("title")),
            "no centred title at 700 pt either"
        );

        // Under 640 Open and Help go; Save and Aa stay.
        let narrow = toolbar_elements(&temp, scene_reader, 620.0);
        assert!(!has_key(&narrow, "open-file-toolbar"), "Open hides under 640");
        assert!(!has_key(&narrow, "help"), "Help hides under 640");
        assert!(has_key(&narrow, "save-toolbar") && has_key(&narrow, "reading-settings-toolbar"));
        assert!(has_key(&narrow, "pin-toggle"));

        // Under 560 the strip's + goes; Ctrl+T and the tab list remain.
        let tiny = toolbar_elements(&temp, scene_tabs, 540.0);
        assert!(!has_key(&tiny, "new-tab"), "the + hides under 560");
        let mut state = window(&temp);
        scene_tabs(&mut state);
        let before = state.tabs().len();
        let mut tx = Tx::default();
        assert!(state.run_command("file.new-tab", &mut tx), "Ctrl+T still works");
        assert_eq!(state.tabs().len(), before + 1);
    }

    /// Headless proof for T-01/T-03/D-04: the titlebar title stays left of the
    /// caption buttons, tab widths follow their names, and the saved check
    /// occupies the front tab's close slot. The JSON carries the drawn rects
    /// and a11y tree.
    #[test]
    fn the_kit_parity_proof_records_the_title_measured_widths_and_saved_check() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tabs(&mut state);
        let saved_key = format!("tab-saved-{}", tab_key(state.active_tab().expect("a front tab").id));
        let mut runtime = rune::Runtime::new(state, view, (1280.0, 900.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        for _ in 0..40 {
            runtime.frame(1.0 / 60.0);
        }
        let elements = runtime.elements();
        let describe =
            |e: &ElementInfo| serde_json::json!({ "key": e.key, "role": e.role, "label": e.label, "rect": e.rect });
        let pick = |key: &str| {
            elements.iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no element {key}"))
        };
        let (title, titlebar, captions, leading, trailing, saved) = (
            pick("window-title"),
            pick("window-titlebar"),
            pick("window-caption-minimize"),
            pick("leading"),
            pick("trailing"),
            pick(&saved_key),
        );
        let tabs: Vec<serde_json::Value> = elements
            .iter()
            .filter(|e| e.key.as_deref().is_some_and(|key| key.starts_with("t-tab-")))
            .map(describe)
            .collect();
        let widths: Vec<f32> = tabs.iter().map(|tab| tab["rect"][2].as_f64().unwrap_or(0.0) as f32).collect();
        assert!(
            widths.iter().copied().fold(0.0, f32::max) - widths.iter().copied().fold(f32::INFINITY, f32::min) > 10.0,
            "the names give different widths: {widths:?}"
        );
        assert!(
            (titlebar.rect[1]).abs() < 0.5 && (titlebar.rect[3] - crate::titlebar::TITLEBAR_HEIGHT).abs() < 0.5,
            "the title row is at the top and 32 pt tall: {:?}",
            titlebar.rect
        );
        assert!(
            title.rect[0] >= titlebar.rect[0] && title.rect[0] < captions.rect[0],
            "the title sits in the title row left of the captions: {:?} before {:?}",
            title.rect,
            captions.rect
        );
        assert!(
            title.rect[0] + title.rect[2] <= captions.rect[0] + 1.0,
            "the title ends before the trailing caption controls: {:?} / {:?}",
            title.rect,
            captions.rect
        );
        let front_key = format!("t-{}", tab_key(runtime.state.active_tab().expect("a front tab").id));
        let front = pick(&front_key).rect;
        assert!(saved.rect[0] > front[0] + front[2] - 32.0, "the check is at the tab's close slot: {:?}", saved.rect);
        let dir = std::path::Path::new("/tmp/opencode/kit-parity");
        std::fs::create_dir_all(dir).unwrap();
        let proof = serde_json::json!({
            "title": describe(title),
            "titlebar": describe(titlebar),
            "captions": describe(captions),
            "leading": describe(leading),
            "trailing": describe(trailing),
            "tabs": tabs,
            "saved": describe(saved),
            "front": front,
            "a11y": runtime.accessibility_json(),
        });
        let mut file = std::fs::File::create(dir.join("elements.json")).unwrap();
        serde_json::to_writer_pretty(&mut file, &proof).unwrap();
        let _ = file.flush();
        let mut note = std::fs::File::create(dir.join("PROOF.md")).unwrap();
        writeln!(note, "# rune-kit parity proof").unwrap();
        writeln!(note, "- title: {:?} in titlebar {:?}", title.rect, titlebar.rect).unwrap();
        writeln!(note, "- measured tab widths: {widths:?}").unwrap();
        writeln!(note, "- saved check: {:?} inside {:?}", saved.rect, front).unwrap();
        note.flush().unwrap();
    }

    // ---- T-15: a tab opened behind says so in the tree ---------------------

    // ---- A-05: tablist/tab accessibility ----------------------------------

    #[test]
    fn the_tablist_names_each_tab_its_panel_and_the_active_reading_time() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tabs(&mut state);
        let front = state.active_tab().map(|tab| tab.id).expect("a front tab");
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
        // A bare runtime does not run the window's poll, which is where the
        // reading time is counted; the app's AppSpec installs this hook.
        runtime.poll = Some(|state: &mut WindowState, now, tx| state.poll(now, tx));
        for t in [0.0, 1.0 / 60.0, 2.0 / 60.0, 3.0 / 60.0, 4.0 / 60.0, 5.0 / 60.0] {
            runtime.frame(t);
        }
        let stats = runtime.state.active_tab().and_then(|tab| tab.view.reading);

        let tree = runtime.accessibility_json();
        let list = a11y(&tree, crate::tab_list::TAB_STRIP_LIST_KEY).expect("the tablist");
        assert_eq!(list["role"], "tab-list");
        assert_eq!(list["name"], "Open documents");

        for tab in runtime.state.tabs() {
            let key = format!("t-{}", tab_key(tab.id));
            let node = a11y(&tree, &key).unwrap_or_else(|| panic!("no tab {key} in {tree}"));
            assert_eq!(node["role"], "tab", "{key} is a tab");
            assert_eq!(node["name"].as_str(), Some(tab.full_title().as_str()), "{key} says its full name");
            assert_eq!(node["controls"], serde_json::json!([SHELL_KEY]), "{key} controls the shell");
            assert!(a11y(&tree, SHELL_KEY).is_some(), "the controlled shell is a real accessibility node");
            let states = a11y_states(node);
            assert_eq!(states.contains(&"selected"), tab.id == front, "{key}'s selected state");
        }

        let active = a11y(&tree, &format!("t-{}", tab_key(front))).expect("the active tab");
        let reading = stats.expect("the front tab's reading time").description();
        assert_eq!(active["description"].as_str(), Some(reading.as_str()), "the tab speaks its reading time");
    }

    #[test]
    fn arrows_home_and_end_rove_over_the_tabs_and_enter_selects_the_focused_one() {
        use rune::{Key, KeyEvent, Mods};
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tabs(&mut state);
        let ids: Vec<_> = state.tabs().iter().map(|tab| tab.id).collect();
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(false, 2.0));
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        let focus_key = |id| format!("t-{}", tab_key(id));
        let focused = |runtime: &rune::Runtime<WindowState>| {
            runtime.elements().into_iter().find(|element| element.focused).and_then(|element| element.key)
        };
        runtime.update(|_, tx| tx.focus(focus_key(ids[0]).clone(), false));
        runtime.frame(2.0 / 60.0);
        assert_eq!(runtime.state.active_index(), 1, "focus alone does not change the active tab");

        runtime.key(KeyEvent { key: Key::Right, mods: Mods::default() });
        runtime.frame(3.0 / 60.0);
        assert_eq!(focused(&runtime), Some(focus_key(ids[1])), "Right roves to the next tab");
        runtime.key(KeyEvent { key: Key::End, mods: Mods::default() });
        runtime.frame(4.0 / 60.0);
        assert_eq!(focused(&runtime), Some(focus_key(*ids.last().unwrap())), "End roves to the last tab");
        runtime.key(KeyEvent { key: Key::Home, mods: Mods::default() });
        runtime.frame(5.0 / 60.0);
        assert_eq!(focused(&runtime), Some(focus_key(ids[0])), "Home roves to the first tab");
        runtime.key(KeyEvent { key: Key::Left, mods: Mods::default() });
        runtime.frame(6.0 / 60.0);
        assert_eq!(focused(&runtime), Some(focus_key(*ids.last().unwrap())), "Left wraps to the last tab");

        runtime.key(KeyEvent { key: Key::Text(" ".into()), mods: Mods::default() });
        runtime.frame(7.0 / 60.0);
        assert_eq!(runtime.state.active_index(), ids.len() - 1, "Space selects the roved tab");
    }

    #[test]
    fn a_pulsing_background_tab_reads_unread_until_it_is_activated() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tabs(&mut state);
        let behind = state.tabs()[2].id;
        let key = format!("t-{}", tab_key(behind));
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();
        assert_eq!(
            a11y(&tree, &key).and_then(|node| node.get("description")).and_then(|value| value.as_str()),
            None,
            "no mark before the pulse"
        );

        runtime.update(|state: &mut WindowState, _| {
            if let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == behind) {
                tab.view.pulse = Some(crate::window::TabPulse { seq: 7, until: 10.0 });
            }
        });
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();
        assert_eq!(
            a11y(&tree, &key).and_then(|node| node.get("description")).and_then(|value| value.as_str()),
            Some("Unread"),
            "the kit's Unread mark names the new tab"
        );

        // A dirty background tab keeps the stronger Attention words.
        runtime.update(|state: &mut WindowState, _| {
            if let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == behind) {
                tab.view.dirty = true;
            }
        });
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();
        assert_eq!(
            a11y(&tree, &key).and_then(|node| node.get("description")).and_then(|value| value.as_str()),
            Some("Needs attention")
        );
    }

    // ---- Window chrome and the final modal (ADR-028, W-05, OI-051) --------

    #[test]
    fn the_pane_grips_are_focusable_with_localized_names() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_tabs(&mut state);
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        let elements = runtime.elements();
        for (key, label) in
            [("sidebar-grip", lmdv_i18n::t!("pane.resizeTree")), ("inspector-grip", lmdv_i18n::t!("pane.resizeToc"))]
        {
            let grip = by_key(&elements, key);
            assert_eq!(grip.role, "separator", "{key} keeps its separator role");
            assert!(grip.focusable, "{key} is a Tab stop");
            assert!((grip.opacity - 1.0).abs() < 0.001, "{key} keeps a visible ring, no opacity dim");
            assert_eq!(grip.label.as_deref(), Some(label), "{key} uses the app's catalog name");
        }
    }

    #[test]
    fn a_lone_reading_tab_no_longer_drags_the_window_and_multiple_tabs_keep_selecting() {
        let temp = TempDir::new().unwrap();

        let mut state = window(&temp);
        scene_reader(&mut state);
        let lone = format!("t-{}", tab_key(state.active_tab().expect("a tab").id));
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.frame(0.0);
        let (x, y) = runtime.find(&lone).expect("the lone tab slot");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.frame(0.0);
        runtime.pointer_move(x + 12.0, y);
        runtime.frame(0.0);
        assert_eq!(
            runtime.take_titlebar_action(),
            None,
            "ADR-030: only the titlebar moves the window; the lone tab no longer drags it"
        );
        runtime.pointer_up(x + 12.0, y);
        runtime.frame(0.0);

        let mut state = window(&temp);
        scene_tabs(&mut state);
        let front = state.active_tab().map(|tab| tab.id).expect("a front tab");
        let behind = state.tabs().iter().find(|tab| tab.id != front).expect("another tab").id;
        let key = format!("t-{}", tab_key(behind));
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.frame(0.0);
        let (x, y) = runtime.find(&key).expect("a background tab slot");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
        assert_eq!(runtime.take_titlebar_action(), None, "several tabs do not drag the window");
        assert_eq!(runtime.state.active_tab().map(|tab| tab.id), Some(behind), "the tab still selects");
    }

    #[test]
    fn the_external_open_dialog_asks_before_the_hand_off() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_external_open(&mut state);
        let title = state.prompt().expect("the prompt").title().to_owned();
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();
        let dialog = a11y(&tree, "editor-dialog").expect("the modal dialog");
        assert_eq!(dialog["role"], "dialog");
        assert_eq!(dialog["name"].as_str(), Some(title.as_str()));
        let body = dialog["description"].as_str().expect("the dialog's body");
        assert!(body.contains("manual.pdf"), "the body names the file: {body}");
        assert!(body.contains("Open externally?"), "OI-051 asks before handing off: {body}");
        assert_eq!(a11y(&tree, "prompt-primary").and_then(|node| node["name"].as_str()), Some("Open"));
        assert_eq!(a11y(&tree, "prompt-cancel").and_then(|node| node["name"].as_str()), Some("Cancel"));

        let (x, y) = runtime.find("prompt-cancel").expect("the Cancel button");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
        assert!(runtime.state.prompt().is_none(), "Cancel closes the ask without a hand-off");
    }

    #[test]
    fn the_update_notice_only_opens_on_the_explicit_button() {
        let temp = TempDir::new().unwrap();
        let mut state = window(&temp);
        scene_update_notice(&mut state);
        let expected = match state.prompt().expect("the release prompt") {
            crate::editor::Prompt::UpdateAvailable { url, .. } => url.clone(),
            other => panic!("expected the update prompt, got {other:?}"),
        };

        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        runtime.frame(0.0);
        let tree = runtime.accessibility_json();
        let dialog = a11y(&tree, "editor-dialog").expect("the modal dialog");
        assert_eq!(dialog["name"].as_str(), Some("A newer lmdv is available"));
        assert_eq!(a11y(&tree, "prompt-primary").and_then(|node| node["name"].as_str()), Some("Open release page"));
        assert_eq!(runtime.take_url_requests(), Vec::<String>::new(), "the notice never auto-opens");

        let (x, y) = runtime.find("prompt-primary").expect("the Open release page button");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.0);
        assert_eq!(runtime.take_url_requests(), vec![expected], "only the press opens the page");
        assert!(runtime.state.prompt().is_none(), "the dialog closes after the choice");
    }
}

#[cfg(test)]
mod feature_scene_tests {
    use super::*;
    use crate::test_support;
    use rune::ElementInfo;
    use tempfile::TempDir;

    fn render(state: WindowState) -> Vec<ElementInfo> {
        let mut runtime = rune::Runtime::new(state, view, (1100.0, 760.0), rune::Env::new(true, 2.0));
        runtime.frame(0.0);
        runtime.frame(0.0);
        runtime.elements()
    }

    fn has_key(elements: &[ElementInfo], key: &str) -> bool {
        elements.iter().any(|element| element.key.as_deref() == Some(key))
    }

    fn text_at(elements: &[ElementInfo], key: &str) -> Option<String> {
        elements.iter().find(|element| element.key.as_deref() == Some(key)).and_then(|element| element.text.clone())
    }

    #[test]
    fn bookmark_scenes_draw_the_outline_section_and_both_dialogs() {
        let temp = TempDir::new().unwrap();
        let mut outline = WindowState::new(test_support::shared(&temp));
        scene_reader_bookmarks(&mut outline);
        let elements = render(outline);
        assert!(has_key(&elements, "outline-bookmarks-header"));
        assert!(has_key(&elements, "outline-bookmark-0"));
        assert!(has_key(&elements, "outline-bookmark-1"));

        let mut dialog = WindowState::new(test_support::shared(&temp));
        scene_bookmark_dialog(&mut dialog);
        let elements = render(dialog);
        assert!(has_key(&elements, "bookmark-row-0"));
        assert!(has_key(&elements, "bookmark-row-1"));
        assert!(has_key(&elements, "bookmark-hint"));

        let mut add = WindowState::new(test_support::shared(&temp));
        scene_bookmark_add(&mut add);
        let elements = render(add);
        assert!(has_key(&elements, "bookmark-name-input"));
        assert!(has_key(&elements, "bookmark-add"));
    }

    #[test]
    fn the_reader_regex_scene_draws_the_toggles_and_a_real_count() {
        let temp = TempDir::new().unwrap();
        let mut state = WindowState::new(test_support::shared(&temp));
        scene_reader_find_regex(&mut state);
        let elements = render(state);
        assert!(has_key(&elements, "reader-find-bar"));
        assert!(has_key(&elements, "reader-find-whole-word"));
        assert!(has_key(&elements, "reader-find-regex"));
        let regex = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("reader-find-regex"))
            .expect("the regex toggle");
        assert_eq!(regex.expanded, Some(true), "the toggle shows that regex mode is on");
        let count = text_at(&elements, "reader-find-count").expect("the counter");
        assert!(count != "0/0", "the regex query matched: {count}");
    }

    #[test]
    fn the_editor_wiki_scene_draws_the_suggestion_popup() {
        let temp = TempDir::new().unwrap();
        let mut state = WindowState::new(test_support::shared(&temp));
        scene_editor_wiki(&mut state);
        assert!(state.wiki_menu().is_some());
        let elements = render(state);
        assert!(has_key(&elements, "wiki-menu"), "the completion popup is drawn");
        assert!(has_key(&elements, "wiki-item-0"));
        assert!(has_key(&elements, "wiki-item-1"));
        let labels: Vec<String> = elements
            .iter()
            .filter(|element| element.role == "menuitem")
            .filter_map(|element| element.label.clone())
            .collect();
        assert!(labels.contains(&"[[README]]".to_owned()), "{labels:?}");
        assert!(labels.contains(&"[[reading-list]]".to_owned()), "{labels:?}");
    }

    #[test]
    fn the_editor_transforms_scene_shows_the_transformed_source() {
        let temp = TempDir::new().unwrap();
        let mut state = WindowState::new(test_support::shared(&temp));
        scene_editor_transforms(&mut state);
        let text = state
            .active_tab()
            .and_then(|tab| tab.view.editor.as_ref())
            .map(|editor| editor.text().to_owned())
            .expect("the editor");
        assert!(text.contains("Hello World"), "{text:?}");
        assert!(text.contains("- [x] first task"), "{text:?}");
        assert!(text.contains("- [ ] done task"), "{text:?}");
        assert!(text.contains("3. alpha\n4. beta\n5. gamma"), "{text:?}");
        let elements = render(state);
        assert!(has_key(&elements, "editor-source"));
    }
}
