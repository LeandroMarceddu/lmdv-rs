//! The settings dialog's view: one modal over the window with an Appearance,
//! an Editor and a General section, a reset confirmation and a close button.
//!
//! Every control reads the live [`lmdv_core::Prefs`] and every change calls one
//! of [`crate::settings`]'s actions, so the dialog, the window behind it and
//! every other open window show the same values after the next frame. The
//! modal is Rune's: the scrim, `role=dialog`, focus trap and focus return are
//! the same pieces the command palette uses, and Escape backs out one layer at
//! a time.

use rune::{Align, Color, Cursor, Cx, El, ScrollSpec, Shadow, TextStyle, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Select, Switch, TextInput};

use crate::icons;
use crate::settings::{
    COLUMN_WIDTHS, LARGE_FILE_MODES, LINE_HEIGHTS, READER_FONTS, SETTINGS_APPEARANCE, SETTINGS_BODY, SETTINGS_BREAK_H1,
    SETTINGS_CLOSE, SETTINGS_CLOSE_FOOTER, SETTINGS_DEFAULT_MD, SETTINGS_DEFAULT_MD_ROW, SETTINGS_EDITOR,
    SETTINGS_FONT, SETTINGS_FORMAT_BAR, SETTINGS_GENERAL, SETTINGS_KEY, SETTINGS_LANGUAGE, SETTINGS_LANGUAGE_TRIGGER,
    SETTINGS_LARGE_FILE, SETTINGS_PAGE, SETTINGS_PANEL, SETTINGS_PANELS, SETTINGS_RESET, SETTINGS_RESET_CANCEL,
    SETTINGS_RESET_CONFIRM, SETTINGS_RESTORE, SETTINGS_SCRIM, SETTINGS_SHORTCUT_RESET, SETTINGS_SHORTCUT_ROW,
    SETTINGS_SHORTCUT_UNBIND, SETTINGS_SHORTCUTS, SETTINGS_SIZE, SETTINGS_SPACING, SETTINGS_SPELL_DICTIONARY_CHOOSE,
    SETTINGS_SPELL_DICTIONARY_ROW, SETTINGS_SPELLCHECK, SETTINGS_THEME, SETTINGS_THEME_EDITOR, SETTINGS_THEME_EXPORT,
    SETTINGS_THEME_IMPORT, SETTINGS_THEME_INPUT, SETTINGS_THEME_RESET, SETTINGS_THEME_TOKEN, SETTINGS_TITLE,
    SETTINGS_TOOLBAR_SIZE, SETTINGS_WIDTH, SIDE_SIZES, SettingsPage, THEMES, TOOLBAR_BUTTON_SIZES, column_width_label,
    default_markdown_detail, default_markdown_supported, font_label, large_file_label, line_height_label,
    side_size_label, theme_index, theme_label, toolbar_button_size_label,
};
use crate::theme_editor::{COLOR_TOKENS, SPACING_TOKENS, token_label};
use crate::window::WindowState;

/// The panel's widest.
pub const SETTINGS_WIDTH_PTS: f32 = 600.0;
/// The narrowest a panel may get when the window is small.
pub const SETTINGS_MIN_WIDTH: f32 = 380.0;
/// The body's tallest before it scrolls.
pub const SETTINGS_BODY_MAX: f32 = 680.0;

/// The modal layer.
pub(crate) fn overlay(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    if !state.settings_is_open() {
        return;
    }
    let [width, height] = cx.layout_size("window-body").unwrap_or([1100.0, 760.0]);
    let panel_width = (width - 48.0).clamp(SETTINGS_MIN_WIDTH, SETTINGS_WIDTH_PTS);
    let body_max = (height - 200.0).clamp(120.0, SETTINGS_BODY_MAX);

    let scrim = el()
        .key(SETTINGS_SCRIM)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(kit.c.scrim.mix(Color::BLACK, 0.45))
        .a11y_hidden()
        .on_press(|state: &mut WindowState| state.close_settings());

    // The language listbox is a Rune modal of its own and must draw above the
    // panel, so it collects into its own layer appended after the root.
    let mut popups = Vec::new();
    let panel = panel(state, kit, panel_width, body_max, cx.system_dark(), &mut popups);

    let centred =
        col().key("settings-layer").absolute(0.0, 0.0).w_full().h_full().py(40.0).px(24.0).items_center().child(panel);
    let root = el()
        .key(SETTINGS_KEY)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .label(lmdv_i18n::t!("set.title"))
        .focusable(true)
        .no_focus_ring()
        .modal_tx(false, |state: &mut WindowState, _: &mut Tx| state.close_settings())
        .on_key(|state: &mut WindowState, event, tx: &mut Tx| state.settings_key(event, tx))
        .child(scrim)
        .child(centred);
    layer.push(root);
    layer.extend(popups);
}

/// The dialog panel: title, scrolling sections, footer.
fn panel(state: &WindowState, kit: &Kit, width: f32, body_max: f32, system_dark: bool, popups: &mut Vec<El>) -> El {
    let c = &kit.c;
    let header = row()
        .key("settings-header")
        .w_full()
        .h(52.0)
        .px(20.0)
        .gap(10.0)
        .center_y()
        .child(
            text(lmdv_i18n::t!("set.title"))
                .key(SETTINGS_TITLE)
                .role("heading")
                .level(1)
                .font(TextStyle { line_height: 22.0, ..kit.ty.ui_medium })
                .color(c.text_base)
                .grow(1.0),
        )
        .child(
            IconButton::new(kit.glyph.close)
                .variant(IconButtonVariant::GhostMuted)
                .label(lmdv_i18n::t!("set.close"))
                .help(lmdv_i18n::t!("set.closeButton"))
                .on_press(|state: &mut WindowState| state.close_settings())
                .build(kit)
                .key(SETTINGS_CLOSE),
        );

    let mut body = col()
        .key(SETTINGS_BODY)
        .w_full()
        .max_h(body_max)
        .min_h(0.0)
        .px(20.0)
        .pb(10.0)
        .scroll(ScrollSpec { stick_bottom: false });
    body = match state.settings_page() {
        SettingsPage::General => body
            .child(section_header(SETTINGS_APPEARANCE, lmdv_i18n::t!("set.appearance"), kit))
            .child(appearance_rows(state, kit))
            .child(section_header(SETTINGS_EDITOR, lmdv_i18n::t!("set.editor"), kit))
            .child(editor_rows(state, kit))
            .child(section_header(SETTINGS_GENERAL, lmdv_i18n::t!("set.general"), kit))
            .child(general_rows(state, kit, popups)),
        SettingsPage::Shortcuts => body.child(shortcuts_page(state, kit)),
        SettingsPage::Theme => body.child(theme_page(state, kit, system_dark)),
    };

    col()
        .key(SETTINGS_PANEL)
        .role("dialog")
        .label(lmdv_i18n::t!("set.title"))
        .w(width)
        .radius(10.0)
        .fill(c.layer_01)
        .border(1.0, c.border_strong)
        .shadow(12.0, 40.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.30 })
        .preserve_focus_on_press(true)
        .child(header)
        .child(page_selector(state, kit))
        .child(el().key("settings-rule").w_full().h(1.0).fill(c.border_muted))
        .child(body)
        .child(el().key("settings-rule-2").w_full().h(1.0).fill(c.border_muted))
        .child(footer(state, kit))
}

/// The General / Shortcuts / Theme page selector.
fn page_selector(state: &WindowState, kit: &Kit) -> El {
    let labels: Vec<String> = SettingsPage::ALL.iter().map(|page| page.label().to_owned()).collect();
    segmented(
        kit,
        SETTINGS_PAGE,
        lmdv_i18n::t!("set.title"),
        &labels,
        SettingsPage::ALL.iter().position(|page| *page == state.settings_page()).unwrap_or(0),
        false,
        |state: &mut WindowState, index| state.set_settings_page(SettingsPage::ALL[index]),
    )
    .w_fit()
    .mx(20.0)
    .mb(4.0)
}

/// OI-225: the command list with each command's current chord. Clicking a
/// chord records the next key press; a conflicting chord is refused visibly.
fn shortcuts_page(state: &WindowState, kit: &Kit) -> El {
    let mut rows =
        col().w_full().child(section_header(SETTINGS_SHORTCUTS, lmdv_i18n::t!("set.pageShortcuts"), kit)).child(
            text(lmdv_i18n::t!("set.shortcutDetail"))
                .key("settings-shortcut-detail")
                .font(kit.ty.small.lh(15.0))
                .color(kit.c.text_faint)
                .wrap()
                .pb(6.0),
        );
    for command in state.shortcut_commands() {
        let id = command.id;
        let recording = state.settings.recording.as_deref() == Some(id);
        let label = crate::commands::command_title(state, command);
        let shown =
            if recording { lmdv_i18n::t!("set.shortcutRecording").to_owned() } else { state.shortcut_display(id) };
        let chord = Button::new(shown)
            .variant(if recording { ButtonVariant::Contrast } else { ButtonVariant::Outline })
            .on_press(move |state: &mut WindowState, _: &mut Tx| state.start_shortcut_recording(id.to_owned()))
            .build(kit)
            .key(format!("{SETTINGS_SHORTCUT_ROW}{id}"));
        // OI-239: only a command with an override gets an Unbind control.
        // Clearing it restores the shipped caption in Help, the palette and
        // the compact `?` overlay on the next frame, since each resolves its
        // keycaps from the overrides it reads while drawing.
        let mut controls = row().gap(8.0).center_y().child(chord);
        if state.shared().prefs().shortcut(id).is_some() {
            controls = controls.child(
                Button::new(lmdv_i18n::t!("set.shortcutUnbind"))
                    .variant(ButtonVariant::Outline)
                    .on_press(move |state: &mut WindowState| {
                        state.unbind_shortcut(id);
                    })
                    .build(kit)
                    .key(format!("{SETTINGS_SHORTCUT_UNBIND}{id}")),
            );
        }
        rows = rows.child(setting_row(&format!("settings-shortcut-item-{id}"), &label, None, controls, kit));
    }
    if let Some(conflict) = &state.settings.last_conflict {
        let title = crate::commands::lookup_command(&conflict.command)
            .map(|command| crate::commands::command_title(state, command))
            .unwrap_or_else(|| conflict.command.clone());
        rows = rows.child(
            text(lmdv_i18n::t!(
                "set.shortcutConflict",
                "chord" => crate::commands::chord_text(&conflict.chord),
                "cmd" => title
            ))
            .key("settings-shortcut-conflict")
            .role("status")
            .font(kit.ty.small)
            .color(kit.c.danger.fg)
            .wrap()
            .py(6.0),
        );
    }
    let reset = Button::new(lmdv_i18n::t!("set.shortcutReset"))
        .variant(ButtonVariant::Outline)
        .on_press(|state: &mut WindowState| state.reset_shortcuts())
        .build(kit)
        .key(SETTINGS_SHORTCUT_RESET);
    rows.child(section_header("settings-shortcut-actions-header", lmdv_i18n::t!("set.shortcutReset"), kit)).child(
        setting_row(
            "settings-shortcut-actions",
            lmdv_i18n::t!("set.shortcutReset"),
            Some(lmdv_i18n::t!("set.shortcutResetDetail")),
            reset,
            kit,
        ),
    )
}

/// OI-226: the theme editor. Every token row selects the field below; a valid
/// edit is applied to a derived `DocTheme` on the next frame.
fn theme_page(state: &WindowState, kit: &Kit, system_dark: bool) -> El {
    let c = &kit.c;
    let edit = state.theme_edit_or_snapshot(system_dark);
    let mut page =
        col().w_full().child(section_header(SETTINGS_THEME_EDITOR, lmdv_i18n::t!("set.pageTheme"), kit)).child(
            text(lmdv_i18n::t!("set.themeDetail"))
                .key("settings-theme-detail")
                .font(kit.ty.small.lh(15.0))
                .color(c.text_faint)
                .wrap()
                .pb(6.0),
        );

    if state.shared().prefs().theme_edit.is_some() {
        page = page.child(
            text(lmdv_i18n::t!("set.themeDerived"))
                .key("settings-theme-derived")
                .role("status")
                .font(kit.ty.small_medium)
                .color(c.text_accent)
                .pb(4.0),
        );
    }

    let mut colors =
        col().w_full().child(section_header("settings-theme-colors", lmdv_i18n::t!("set.themeColors"), kit));
    for name in COLOR_TOKENS {
        let value = edit.colors.get(name).cloned().unwrap_or_default();
        let label = format!("{}: {}", token_label(name), value);
        colors = colors.child(theme_token_button(kit, name, &label, &format!("{SETTINGS_THEME_TOKEN}{name}")));
    }
    page = page.child(colors);

    let mut spacing =
        col().w_full().child(section_header("settings-theme-spacing", lmdv_i18n::t!("set.themeSpacing"), kit));
    for name in SPACING_TOKENS {
        let value = edit.spacing.get(name).copied().map(crate::theme_editor::format_token_value).unwrap_or_default();
        let label = format!("{}: {}", token_label(name), value);
        spacing = spacing.child(theme_token_button(kit, name, &label, &format!("{SETTINGS_THEME_TOKEN}{name}")));
    }
    page = page.child(spacing);

    let selected = state.settings.theme_selected.as_deref();
    let input = TextInput::new(&state.settings.theme_token_edit)
        .label(lmdv_i18n::t!("set.themeSelect"))
        .placeholder(selected.map_or_else(|| lmdv_i18n::t!("set.themeSelect").to_owned(), token_label_to_owned))
        .width(Some(180.0))
        .on_edit(|state: &mut WindowState| &mut state.settings.theme_token_edit)
        .on_change(|state: &mut WindowState, _: &mut Tx| state.theme_token_changed())
        .build(kit)
        .multi_caret_click(rune::MultiCaretClick::Primary)
        .key(SETTINGS_THEME_INPUT);
    page = page.child(setting_row("settings-theme-value-row", lmdv_i18n::t!("set.themeSelect"), None, input, kit));
    if state.settings.theme_invalid {
        page = page.child(
            text(lmdv_i18n::t!("set.themeInvalid"))
                .key("settings-theme-invalid")
                .role("status")
                .font(kit.ty.small)
                .color(c.danger.fg)
                .pb(4.0),
        );
    }

    let busy = state.theme_io.is_busy();
    let export = Button::new(lmdv_i18n::t!("set.themeExport"))
        .variant(ButtonVariant::Outline)
        .disabled(busy)
        .on_press(|state: &mut WindowState, tx: &mut Tx| state.export_theme_json(tx))
        .build(kit)
        .key(SETTINGS_THEME_EXPORT);
    let import = Button::new(lmdv_i18n::t!("set.themeImport"))
        .variant(ButtonVariant::Outline)
        .disabled(busy)
        .on_press(|state: &mut WindowState, tx: &mut Tx| state.import_theme_json(tx))
        .build(kit)
        .key(SETTINGS_THEME_IMPORT);
    let reset = Button::new(lmdv_i18n::t!("set.themeReset"))
        .variant(ButtonVariant::Outline)
        .on_press(|state: &mut WindowState| state.reset_theme_edit())
        .build(kit)
        .key(SETTINGS_THEME_RESET);
    page.child(section_header("settings-theme-actions-header", lmdv_i18n::t!("set.pageTheme"), kit))
        .child(row().key("settings-theme-actions").w_full().gap(8.0).py(6.0).child(export).child(import).child(reset))
}

fn token_label_to_owned(name: &str) -> String {
    token_label(name).to_owned()
}

fn theme_token_button(kit: &Kit, name: &str, label: &str, key: &str) -> El {
    let name = name.to_owned();
    Button::new(label.to_owned())
        .variant(ButtonVariant::Outline)
        .on_press(move |state: &mut WindowState, tx: &mut Tx| {
            state.select_theme_token(name.clone());
            tx.focus(SETTINGS_THEME_INPUT, false);
        })
        .build(kit)
        .key(key.to_owned())
}

/// A section's heading.
fn section_header(key: &str, title: &str, kit: &Kit) -> El {
    text(title)
        .key(key)
        .role("heading")
        .level(2)
        .font(kit.ty.small_medium)
        .color(kit.c.text_faint)
        .w_full()
        .pt(12.0)
        .pb(2.0)
}

/// The Appearance section: theme, text size, toolbar button size, font,
/// spacing, column width and side-panel size (P-01/R-02).
fn appearance_rows(state: &WindowState, kit: &Kit) -> El {
    let prefs = state.shared().prefs();
    let theme_labels: Vec<String> = THEMES.iter().copied().map(theme_label).map(str::to_owned).collect();
    let theme = segmented(
        kit,
        SETTINGS_THEME,
        lmdv_i18n::t!("rs.theme"),
        &theme_labels,
        theme_index(prefs.theme),
        true,
        |state: &mut WindowState, index: usize| state.set_theme(THEMES[index]),
    );

    let size = row()
        .key(SETTINGS_SIZE)
        .role("group")
        .label(lmdv_i18n::t!("keys.textSize"))
        .gap(6.0)
        .center_y()
        .child(
            IconButton::new(&icons::MINUS)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .disabled(!state.can_shrink_reader())
                .label(lmdv_i18n::t!("rs.smaller"))
                .help(lmdv_i18n::t!("rs.smaller"))
                .on_press(|state: &mut WindowState| state.bump_reader_size(-1))
                .build(kit)
                .key(format!("{SETTINGS_SIZE}-down")),
        )
        .child(
            text(format!("{} px", lmdv_i18n::number(i64::from(prefs.reader.size))))
                .key(format!("{SETTINGS_SIZE}-value"))
                .role("spinbutton")
                .label(lmdv_i18n::t!("keys.textSize"))
                .range_value(f64::from(prefs.reader.size), 13.0, 22.0)
                .range_step(1.0)
                .focusable(true)
                .focus_ring(2.0, 1.0, kit.c.border_focus)
                .on_step(|state: &mut WindowState, delta: i32, _: &mut Tx| state.bump_reader_size(delta.signum()))
                .on_step_limit(|state: &mut WindowState, max: bool, _: &mut Tx| {
                    state.set_reader_size(if max { 22 } else { 13 });
                })
                .font(kit.ty.ui_medium)
                .color(kit.c.text_base)
                .min_w(58.0)
                .align(Align::Center),
        )
        .child(
            IconButton::new(&icons::PLUS)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .disabled(!state.can_grow_reader())
                .label(lmdv_i18n::t!("rs.larger"))
                .help(lmdv_i18n::t!("rs.larger"))
                .on_press(|state: &mut WindowState| state.bump_reader_size(1))
                .build(kit)
                .key(format!("{SETTINGS_SIZE}-up")),
        );

    let font_labels: Vec<String> = READER_FONTS.iter().copied().map(font_label).map(str::to_owned).collect();
    let font = segmented(
        kit,
        SETTINGS_FONT,
        lmdv_i18n::t!("rs.font"),
        &font_labels,
        READER_FONTS.iter().position(|font| *font == prefs.reader.font).unwrap_or(0),
        false,
        |state: &mut WindowState, index: usize| state.set_reader_font(READER_FONTS[index]),
    );

    let line_labels: Vec<String> = LINE_HEIGHTS.iter().copied().map(line_height_label).map(str::to_owned).collect();
    let spacing = segmented(
        kit,
        SETTINGS_SPACING,
        lmdv_i18n::t!("rs.spacing"),
        &line_labels,
        LINE_HEIGHTS.iter().position(|line| *line == prefs.reader.line_height).unwrap_or(1),
        false,
        |state: &mut WindowState, index: usize| state.set_line_height(LINE_HEIGHTS[index]),
    );

    let width_labels: Vec<String> = COLUMN_WIDTHS.iter().copied().map(column_width_label).map(str::to_owned).collect();
    let width = segmented(
        kit,
        SETTINGS_WIDTH,
        lmdv_i18n::t!("rs.width"),
        &width_labels,
        COLUMN_WIDTHS.iter().position(|width| *width == prefs.reader.width).unwrap_or(1),
        false,
        |state: &mut WindowState, index: usize| state.set_column_width(COLUMN_WIDTHS[index]),
    );

    let side_labels: Vec<String> = SIDE_SIZES.iter().copied().map(side_size_label).map(str::to_owned).collect();
    let panels = segmented(
        kit,
        SETTINGS_PANELS,
        lmdv_i18n::t!("rs.panels"),
        &side_labels,
        SIDE_SIZES.iter().position(|size| *size == prefs.reader.side_size).unwrap_or(1),
        false,
        |state: &mut WindowState, index: usize| state.set_side_size(SIDE_SIZES[index]),
    );

    let toolbar_labels: Vec<String> =
        TOOLBAR_BUTTON_SIZES.iter().copied().map(toolbar_button_size_label).map(str::to_owned).collect();
    let toolbar_size = segmented(
        kit,
        SETTINGS_TOOLBAR_SIZE,
        lmdv_i18n::t!("set.toolbarButtons"),
        &toolbar_labels,
        TOOLBAR_BUTTON_SIZES.iter().position(|size| *size == prefs.toolbar_buttons).unwrap_or(0),
        false,
        |state: &mut WindowState, index: usize| state.set_toolbar_button_size(TOOLBAR_BUTTON_SIZES[index]),
    );

    col()
        .w_full()
        .child(setting_row("settings-row-theme", lmdv_i18n::t!("rs.theme"), None, theme, kit))
        .child(setting_row("settings-row-size", lmdv_i18n::t!("keys.textSize"), None, size, kit))
        .child(setting_row("settings-row-toolbar-size", lmdv_i18n::t!("set.toolbarButtons"), None, toolbar_size, kit))
        .child(setting_row("settings-row-font", lmdv_i18n::t!("rs.font"), None, font, kit))
        .child(setting_row("settings-row-spacing", lmdv_i18n::t!("rs.spacing"), None, spacing, kit))
        .child(setting_row(
            "settings-row-width",
            lmdv_i18n::t!("rs.width"),
            Some(lmdv_i18n::t!("set.widthDetail")),
            width,
            kit,
        ))
        .child(setting_row(
            "settings-row-panels",
            lmdv_i18n::t!("rs.panels"),
            Some(lmdv_i18n::t!("set.panelsDetail")),
            panels,
            kit,
        ))
}

/// The Editor section: large-file mode, format bar and the spellcheck toggle.
fn editor_rows(state: &WindowState, kit: &Kit) -> El {
    let prefs = state.shared().prefs();
    let mode_labels: Vec<String> = LARGE_FILE_MODES.iter().copied().map(large_file_label).map(str::to_owned).collect();
    let mode = segmented(
        kit,
        SETTINGS_LARGE_FILE,
        lmdv_i18n::t!("set.largeFile"),
        &mode_labels,
        LARGE_FILE_MODES.iter().position(|mode| *mode == prefs.editor.large_file_mode).unwrap_or(0),
        false,
        |state: &mut WindowState, index: usize| state.set_large_file_mode(LARGE_FILE_MODES[index]),
    );
    let format_bar = Switch::new(prefs.editor.format_bar)
        .label(lmdv_i18n::t!("set.formatBar"))
        .hide_label()
        .on_toggle(|state: &mut WindowState| {
            let shown = state.shared().prefs().editor.format_bar;
            state.set_format_bar(!shown);
        })
        .build(kit)
        .key(SETTINGS_FORMAT_BAR);

    let mut rows = col()
        .w_full()
        .child(setting_row(
            "settings-row-large-file",
            lmdv_i18n::t!("set.largeFile"),
            Some(lmdv_i18n::t!("set.largeFileDetail")),
            mode,
            kit,
        ))
        .child(setting_row(
            "settings-row-format-bar",
            lmdv_i18n::t!("set.formatBar"),
            Some(lmdv_i18n::t!("set.formatBarDetail")),
            format_bar,
            kit,
        ));
    // E-SPELL: the dictionary row always offers importing a user-chosen pair,
    // so spellcheck is usable on a machine with no system Hunspell dictionary.
    let dictionary_detail = match state.spell_availability() {
        Some(availability) => lmdv_i18n::t!("set.spellcheckDetail", "dictionary" => availability.language()),
        None => lmdv_i18n::t!("set.dictionaryMissing").to_owned(),
    };
    let choose_dictionary = Button::new(lmdv_i18n::t!("set.dictionaryChoose"))
        .variant(ButtonVariant::Outline)
        .on_press(|state: &mut WindowState, tx: &mut Tx| state.choose_spell_dictionary(tx))
        .build(kit)
        .key(SETTINGS_SPELL_DICTIONARY_CHOOSE);
    rows = rows.child(setting_row(
        SETTINGS_SPELL_DICTIONARY_ROW,
        lmdv_i18n::t!("set.dictionaryTitle"),
        Some(&dictionary_detail),
        choose_dictionary,
        kit,
    ));
    // E-SPELL: without a dictionary for the launch's locale the toggle row
    // does not exist — no disabled switch, no explanation string.
    if let Some(availability) = state.spell_availability() {
        let language = availability.language();
        let detail = if availability.fallback {
            lmdv_i18n::t!("set.spellcheckFallback", "dictionary" => language)
        } else {
            lmdv_i18n::t!("set.spellcheckDetail", "dictionary" => language)
        };
        let spellcheck = Switch::new(prefs.editor.spellcheck)
            .label(lmdv_i18n::t!("cmd.spell"))
            .hide_label()
            .on_toggle(|state: &mut WindowState| {
                let on = state.shared().prefs().editor.spellcheck;
                state.set_spellcheck(!on);
            })
            .build(kit)
            .key(SETTINGS_SPELLCHECK);
        rows = rows.child(setting_row(
            "settings-row-spellcheck",
            lmdv_i18n::t!("cmd.spell"),
            Some(&detail),
            spellcheck,
            kit,
        ));
    }
    rows
}

/// The General section: language, session restore, the H1 page break and the
/// “default for Markdown files” row (Windows and Linux).
fn general_rows(state: &WindowState, kit: &Kit, popups: &mut Vec<El>) -> El {
    let prefs = state.shared().prefs();
    let options = crate::settings::language_options();
    // Group the options into flat label strings for the kit's listbox.
    let labels: Vec<String> = options.iter().map(|option| option.label.clone()).collect();
    let current = state.language_current();
    let mut select = Select::new(SETTINGS_LANGUAGE, &labels)
        .label(lmdv_i18n::t!("rs.language"))
        .current(Some(current.as_str()))
        .width(200.0)
        // The row sits near the dialog's bottom; the list opens upward so it
        // stays inside a short window.
        .placement(rune_kit::Placement::TopEnd)
        .open(state.settings.language_open)
        .on_toggle(|state: &mut WindowState| {
            state.settings.language_open = !state.settings.language_open;
        })
        .on_close(|state: &mut WindowState| state.settings.language_open = false)
        .on_choose(|state: &mut WindowState, label: &str, _: &mut Tx| {
            state.set_language_label(label);
        });
    select = select.appearance(rune_kit::SelectAppearance::Field);
    let language = select.build(kit, popups).key(SETTINGS_LANGUAGE_TRIGGER);

    let restore = Switch::new(prefs.restore_session)
        .label(lmdv_i18n::t!("set.restore"))
        .hide_label()
        .on_toggle(|state: &mut WindowState| {
            let on = state.shared().prefs().restore_session;
            state.set_restore_session(!on);
        })
        .build(kit)
        .key(SETTINGS_RESTORE);

    let break_h1 = Switch::new(prefs.print_break_h1)
        .label(lmdv_i18n::t!("share.breakH1"))
        .hide_label()
        .on_toggle(|state: &mut WindowState| {
            let on = state.shared().prefs().print_break_h1;
            state.set_print_break_h1(!on);
        })
        .build(kit)
        .key(SETTINGS_BREAK_H1);

    let mut rows = col()
        .w_full()
        .child(setting_row(
            "settings-row-language",
            lmdv_i18n::t!("rs.language"),
            Some(lmdv_i18n::t!("set.languageDetail")),
            language,
            kit,
        ))
        .child(setting_row(
            "settings-row-restore",
            lmdv_i18n::t!("set.restore"),
            Some(lmdv_i18n::t!("set.restoreDetail")),
            restore,
            kit,
        ))
        .child(setting_row(
            "settings-row-break-h1",
            lmdv_i18n::t!("share.breakH1"),
            Some(lmdv_i18n::t!("set.breakH1Detail")),
            break_h1,
            kit,
        ));
    // Windows registers lmdv and then asks the user to confirm in Default apps;
    // Linux writes the XDG entry and the user's mimeapps.list and is done. The
    // row's detail says which of the two the press does; platforms with neither
    // have no row.
    if default_markdown_supported() {
        let button = rune_kit::Button::new(lmdv_i18n::t!("set.defaultMdAction"))
            .variant(rune_kit::ButtonVariant::Outline)
            .on_press(|state: &mut WindowState| state.make_default_markdown())
            .build(kit)
            .key(SETTINGS_DEFAULT_MD);
        rows = rows.child(setting_row(
            SETTINGS_DEFAULT_MD_ROW,
            lmdv_i18n::t!("set.defaultMd"),
            Some(default_markdown_detail()),
            button,
            kit,
        ));
    }
    rows
}

/// The footer: reset (with its confirmation) and close.
fn footer(state: &WindowState, kit: &Kit) -> El {
    let c = &kit.c;
    let mut bar = row().key("settings-footer").w_full().px(16.0).py(10.0).gap(8.0).center_y();
    if state.settings.confirm_reset {
        bar = bar
            .child(
                text(lmdv_i18n::t!("set.resetQuestion"))
                    .key("settings-reset-question")
                    .font(kit.ty.small)
                    .color(c.text_muted)
                    .wrap()
                    .grow(1.0),
            )
            .child(
                rune_kit::Button::new(lmdv_i18n::t!("set.resetConfirm"))
                    .variant(rune_kit::ButtonVariant::Danger)
                    .on_press(|state: &mut WindowState| state.reset_settings())
                    .build(kit)
                    .key(SETTINGS_RESET_CONFIRM),
            )
            .child(
                rune_kit::Button::new(lmdv_i18n::t!("msg.cancel"))
                    .variant(rune_kit::ButtonVariant::Outline)
                    .on_press(|state: &mut WindowState| state.cancel_reset_settings())
                    .build(kit)
                    .key(SETTINGS_RESET_CANCEL),
            );
    } else {
        bar = bar
            .child(
                rune_kit::Button::new(lmdv_i18n::t!("set.reset"))
                    .variant(rune_kit::ButtonVariant::Outline)
                    .disabled(state.prefs_are_default())
                    .on_press(|state: &mut WindowState| state.request_reset_settings())
                    .build(kit)
                    .key(SETTINGS_RESET),
            )
            .child(row().grow(1.0))
            .child(
                rune_kit::Button::new(lmdv_i18n::t!("set.closeButton"))
                    .variant(rune_kit::ButtonVariant::Contrast)
                    .on_press(|state: &mut WindowState| state.close_settings())
                    .build(kit)
                    .key(SETTINGS_CLOSE_FOOTER),
            );
    }
    bar
}

/// One labelled setting: the name and its explanation on the left, the
/// control on the right.
fn setting_row(key: &str, label: &str, detail: Option<&str>, control: El, kit: &Kit) -> El {
    let mut name = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(label.to_owned())
            .key("settings-label")
            .font(TextStyle { line_height: 18.0, ..kit.ty.ui })
            .color(kit.c.text_base),
    );
    if let Some(detail) = detail {
        name = name.child(
            text(detail.to_owned())
                .key("settings-detail")
                .font(kit.ty.small.lh(15.0))
                .color(kit.c.text_faint)
                .wrap()
                .max_lines(2),
        );
    }
    let mut line = row().key(key).w_full().py(6.0).gap(16.0).center_y().child(name).child(control.shrink());
    if let Some(detail) = detail {
        line = line.description(detail.to_owned());
    }
    line
}

/// A local segmented control with unique keys, the kit's look and the radio
/// group semantics the kit's own control carries.
///
/// The kit hard-codes `segment{i}` keys inside every instance; a settings page
/// has six of them, and scripts address controls by key, so this page keys each
/// choice `{prefix}-{i}` instead.
fn segmented<S: 'static>(
    kit: &Kit,
    prefix: &str,
    name: &str,
    labels: &[String],
    selected: usize,
    autofocus: bool,
    pick: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let c = &kit.c;
    let count = labels.len().max(1);
    let font = TextStyle { line_height: 13.0, ..kit.ty.ui };
    let mut root = row()
        .key(prefix)
        .role("radiogroup")
        .label(name)
        .focus_group()
        .h(28.0)
        .center_y()
        .radius(6.0)
        .fill(c.layer_01)
        .box_shadow(Shadow { spread: 0.5, color: c.border_base, ..Default::default() })
        .padding(2.0)
        .gap(2.0);
    for (index, label) in labels.iter().enumerate() {
        let on = selected == index;
        let mut segment = row()
            .key(format!("{prefix}-{index}"))
            .role("radio")
            .label(label.clone())
            .position_in_set(index + 1, count)
            .focusable(true)
            .focus_selected(on)
            .h(24.0)
            .px(10.0)
            .center_y()
            .radius(4.0)
            .cursor(Cursor::Pointer)
            .hit();
        segment = if on {
            segment.fill(c.bg_base).box_shadow(Shadow { spread: 0.5, color: c.border_strong, ..Default::default() })
        } else {
            segment.hover(c.hover).press(c.pressed)
        };
        if autofocus && on {
            segment = segment.autofocus();
        }
        let pick = pick.clone();
        segment = segment
            .child(text(label.clone()).font(font).color(if on { c.text_base } else { c.text_muted }).a11y_hidden())
            .on_press(move |state: &mut S, _: &mut Tx| pick(state, index));
        root = root.child(segment);
    }
    root
}

/// The `settings` headless scene: tabs behind an open dialog with the classic
/// defaults, so a snapshot and tree show every section and control.
pub fn scene_settings(state: &mut WindowState) {
    crate::view::scene_tabs(state);
    state.left.set_open(false);
    state.right.set_open(false);
    if let Some(tab) = state.active_tab_mut() {
        tab.view.outline_hidden = true;
    }
    state.sync_outline();
    state.ui.notice = None;
    state.ui.help = None;
    let mut tx = Tx::default();
    state.open_settings(&mut tx);
}

/// The `settings-shortcuts` headless scene: the command list with the shipped
/// chords, one override (so an Unbind row is visible, OI-239) and an armed
/// recording button.
pub fn scene_settings_shortcuts(state: &mut WindowState) {
    scene_settings(state);
    state.set_settings_page(SettingsPage::Shortcuts);
    state.scene_prefs(|prefs| {
        prefs.set_shortcut("file.new-tab", "Ctrl+F6");
    });
    state.start_shortcut_recording("file.save".into());
}

/// The `settings-theme` headless scene: the token editor with a derived edit so
/// the preview and the derived badge are both visible. OI-232: one edit is a
/// kit-level colour (`bg_accent`) so the chrome, not just the article, changes.
pub fn scene_settings_theme(state: &mut WindowState) {
    scene_settings(state);
    state.set_settings_page(SettingsPage::Theme);
    state.select_theme_token("text".into());
    state.patch_prefs(|prefs| {
        prefs.theme_edit = Some(lmdv_core::ThemeEdit {
            colors: [("text".to_owned(), "#c0392b".to_owned()), ("bg_accent".to_owned(), "#8e44ad".to_owned())]
                .into_iter()
                .collect(),
            spacing: [("block_gap".to_owned(), 18.0)].into_iter().collect(),
        });
    });
    state.select_theme_token("block_gap".into());
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn the_scene_opens_the_dialog_over_a_document() {
        let temp = TempDir::new().unwrap();
        let mut state = WindowState::new(crate::test_support::shared(&temp));
        scene_settings(&mut state);
        assert!(state.settings_is_open());
        assert!(state.active_document_id().is_some(), "the tabs scene leaves a document in front");
        assert!(!state.left.is_open() && !state.right.is_open());
    }

    fn node<'a>(root: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if root.get("key").and_then(|value| value.as_str()) == Some(key) {
            return Some(root);
        }
        root.get("children")?.as_array()?.iter().find_map(|child| node(child, key))
    }

    #[test]
    fn the_text_size_row_has_no_detail_and_the_toolbar_size_row_has_three_choices() {
        let temp = TempDir::new().unwrap();
        let mut state = WindowState::new(crate::test_support::shared(&temp));
        scene_settings(&mut state);
        let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        let tree = crate::test_support::a11y_json(&runtime);

        let size_row = node(&tree, "settings-row-size").expect("the text size row");
        assert!(node(size_row, "settings-detail").is_none(), "only the size row's description was removed");
        let width_row = node(&tree, "settings-row-width").expect("the width row");
        assert!(node(width_row, "settings-detail").is_some(), "the width description stays");
        let panels_row = node(&tree, "settings-row-panels").expect("the panels row");
        assert!(node(panels_row, "settings-detail").is_some(), "the panels description stays");

        let row = node(&tree, "settings-row-toolbar-size").expect("the toolbar size row");
        assert!(node(row, "settings-detail").is_none(), "the new row has no subtext");
        for (index, label) in ["Small", "Regular", "Large"].into_iter().enumerate() {
            let key = format!("{SETTINGS_TOOLBAR_SIZE}-{index}");
            let segment = node(&tree, &key).unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(segment.get("role").and_then(|value| value.as_str()), Some("radio-button"));
            assert_eq!(segment.get("name").and_then(|value| value.as_str()), Some(label));
        }
        assert_eq!(
            node(&tree, &format!("{SETTINGS_TOOLBAR_SIZE}-0"))
                .and_then(|first| first.get("states"))
                .and_then(|states| states.as_array())
                .map(|states| states.iter().any(|state| state.as_str() == Some("checked"))),
            Some(true),
            "Small is the default choice"
        );
    }

    fn scene_tree(scene: fn(&mut WindowState)) -> serde_json::Value {
        let temp = TempDir::new().unwrap();
        let mut state = WindowState::new(crate::test_support::shared(&temp));
        scene(&mut state);
        let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        crate::test_support::a11y_json(&runtime)
    }

    #[test]
    fn oi225_scene_lists_commands_with_chords_and_a_recording_button() {
        let tree = scene_tree(scene_settings_shortcuts);
        assert!(node(&tree, SETTINGS_SHORTCUTS).is_some(), "the shortcuts section is mounted");
        assert!(
            node(&tree, &format!("{SETTINGS_SHORTCUT_ROW}file.save")).is_some(),
            "every command has a chord button"
        );
        assert!(node(&tree, SETTINGS_SHORTCUT_RESET).is_some(), "Reset defaults is present");
        assert!(
            node(&tree, &format!("{SETTINGS_SHORTCUT_UNBIND}file.new-tab")).is_some(),
            "the seeded override row carries an Unbind button"
        );
        assert!(node(&tree, "settings-page-1").is_some(), "the page selector is present");
        let save = node(&tree, &format!("{SETTINGS_SHORTCUT_ROW}file.save")).unwrap();
        assert_eq!(save.get("name").and_then(|value| value.as_str()), Some(lmdv_i18n::t!("set.shortcutRecording")));
    }

    #[test]
    fn oi239_unbind_button_disappears_and_the_default_chord_returns_after_redraw() {
        lmdv_i18n::with_locale("en", || {
            let temp = TempDir::new().unwrap();
            let mut state = WindowState::new(crate::test_support::shared(&temp));
            scene_settings(&mut state);
            state.set_settings_page(SettingsPage::Shortcuts);
            state.assign_shortcut("file.save", "Ctrl+Alt+S".to_owned()).expect("a test override");

            let unbind = format!("{SETTINGS_SHORTCUT_UNBIND}file.save");
            let chord = format!("{SETTINGS_SHORTCUT_ROW}file.save");
            let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 1.0));

            runtime.frame(0.0);
            let before = crate::test_support::a11y_json(&runtime);
            assert_eq!(
                node(&before, &unbind).and_then(|row| row.get("name")).and_then(|value| value.as_str()),
                Some(lmdv_i18n::t!("set.shortcutUnbind")),
                "only an override row carries an Unbind button"
            );
            assert_eq!(
                node(&before, &chord).and_then(|row| row.get("name")).and_then(|value| value.as_str()),
                Some("Ctrl+Alt+S"),
                "the override chord is shown before unbinding"
            );

            // Pressing Unbind calls the model action, which clears the override
            // and broadcasts a redraw to every window.
            runtime.update(|state, _| {
                assert!(state.unbind_shortcut("file.save"));
            });
            runtime.frame(1.0 / 60.0);
            let after = crate::test_support::a11y_json(&runtime);
            assert!(node(&after, &unbind).is_none(), "Unbind disappears once the override is gone");
            assert_eq!(
                node(&after, &chord).and_then(|row| row.get("name")).and_then(|value| value.as_str()),
                Some("Ctrl+S"),
                "the shipped default chord is redrawn"
            );
            assert!(runtime.state.shared().prefs().shortcut("file.save").is_none(), "the override is persisted away");
        });
    }

    #[test]
    fn oi226_scene_shows_token_rows_the_value_field_and_the_file_actions() {
        let tree = scene_tree(scene_settings_theme);
        assert!(node(&tree, SETTINGS_THEME_EDITOR).is_some());
        assert!(node(&tree, &format!("{SETTINGS_THEME_TOKEN}text")).is_some());
        assert!(node(&tree, &format!("{SETTINGS_THEME_TOKEN}block_gap")).is_some());
        assert!(node(&tree, SETTINGS_THEME_INPUT).is_some(), "the value field is mounted");
        assert!(node(&tree, SETTINGS_THEME_EXPORT).is_some());
        assert!(node(&tree, SETTINGS_THEME_IMPORT).is_some());
        assert!(node(&tree, SETTINGS_THEME_RESET).is_some());
        assert!(node(&tree, "settings-theme-derived").is_some(), "the derived badge is shown");
        assert!(node(&tree, &format!("{SETTINGS_THEME_TOKEN}bg_accent")).is_some(), "kit tokens are listed");
    }

    #[test]
    fn page_selector_hugs_its_tabs_inside_the_panel_margin() {
        let temp = TempDir::new().unwrap();
        let mut state = WindowState::new(crate::test_support::shared(&temp));
        scene_settings(&mut state);
        let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(true, 1.0));
        runtime.frame(0.0);
        let elements = runtime.elements();
        let rect = |key: &str| {
            elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };
        let panel = rect(SETTINGS_PANEL);
        let page = rect(SETTINGS_PAGE);
        let first = rect(&format!("{SETTINGS_PAGE}-0"));
        let last = rect(&format!("{SETTINGS_PAGE}-2"));
        assert!(
            (page[0] - (panel[0] + 20.0)).abs() < 0.5,
            "the 20 pt inset is an outer margin, not padding inside the bordered control: page={page:?} panel={panel:?}"
        );
        assert!(
            page[2] < panel[2] * 0.75,
            "the page selector must hug its tabs instead of stretching across the panel: page={page:?} panel={panel:?}"
        );
        assert!(
            (first[0] - (page[0] + 2.0)).abs() < 0.5,
            "the first segment sits inside the 2 pt groove inset: first={first:?} page={page:?}"
        );
        assert!(
            (page[0] + page[2] - (last[0] + last[2])).abs() < 4.0,
            "the bordered control ends just after the last segment: last={last:?} page={page:?}"
        );
    }

    #[test]
    fn oi232_the_scene_edit_reaches_the_window_kit() {
        let temp = TempDir::new().unwrap();
        let mut state = WindowState::new(crate::test_support::shared(&temp));
        scene_settings_theme(&mut state);
        let prefs = state.shared().prefs().clone();
        let edit = prefs.theme_edit.as_ref().expect("the scene derives a theme");
        assert_eq!(edit.colors.get("bg_accent").map(String::as_str), Some("#8e44ad"));
        let kit = crate::appearance::palette_with_edit(prefs.theme, false, prefs.theme_edit.as_ref());
        let plain = crate::appearance::palette(prefs.theme, false);
        assert_eq!(kit.c.bg_accent.hex(), "#8e44adff", "the kit-level edit applies to chrome");
        assert_ne!(kit.c.bg_accent, plain.c.bg_accent, "the built-in kit is untouched");
        assert_eq!(plain.c.bg_accent, crate::appearance::palette(prefs.theme, false).c.bg_accent);
    }
}
