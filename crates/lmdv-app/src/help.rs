//! The full Help dialog: `locales/help/<id>.html` parsed from its small HTML
//! subset and drawn as one scrollable, theme-aware column.
//!
//! The pages use a deliberately small vocabulary — `<h1>`–`<h6>`, `<p>`,
//! `<ul>`/`<li>`, a two-column `<table class="help-keys">`, `<kbd>`, `<code>`,
//! `<strong>`/`<b>`, `<em>`/`<i>`, `<br>`, links and entities. [`parse`] is a
//! tokenizer for exactly those shapes: no HTML engine and no new dependency.
//! Unknown tags are ignored, so a page can grow a wrapper without breaking the
//! dialog. The parsed page is cached per locale id; only the first open pays
//! for the parse.
//!
//! Views stay pure: this module only reads the page text (embedded at build
//! time) and the live palette, and returns elements.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use lmdv_core::ShortcutOverrides;
use rune::{Color, Cx, El, ScrollSpec, Span, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit};

use crate::window::{HelpView, WindowState};

/// The modal root's key.
pub const HELP_KEY: &str = "help-full-root";
/// The scrim's key.
pub const HELP_SCRIM: &str = "help-full-scrim";
/// The panel's key (`role=dialog`).
pub const HELP_PANEL: &str = "help-full-dialog";
/// The dialog title's key.
pub const HELP_TITLE: &str = "help-full-title";
/// The close button's key.
pub const HELP_CLOSE: &str = "help-full-close";
/// The scrolling page body's key.
pub const HELP_BODY: &str = "help-full-body";
/// H-04's About/links row.
pub const HELP_ABOUT: &str = "help-full-about";
/// H-04's repository link.
pub const HELP_REPOSITORY: &str = "help-full-repository";
/// H-04's license link.
pub const HELP_LICENSE: &str = "help-full-license";
/// The version text in the header and the About row.
pub const HELP_VERSION: &str = "help-full-version";
/// The version repeated in the About row.
pub const HELP_ABOUT_VERSION: &str = "help-full-about-version";
/// H-04: the public repository the app is developed in.
pub const HELP_REPOSITORY_URL: &str = "https://github.com/LeandroMarceddu/lmdv-rs";
/// H-04: the MIT license file in the same repository.
pub const HELP_LICENSE_URL: &str = "https://github.com/LeandroMarceddu/lmdv-rs/blob/main/LICENSE";

/// The panel's widest, in points.
pub const HELP_WIDTH: f32 = 720.0;
/// The narrowest the panel gets when the window is small.
pub const HELP_MIN_WIDTH: f32 = 360.0;
/// The body's tallest before it scrolls.
pub const HELP_BODY_MAX: f32 = 620.0;

/// A parsed help page: its blocks in source order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HelpPage {
    /// Top-level blocks.
    pub blocks: Vec<Block>,
}

/// One top-level block of a help page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// A section or sub-section heading.
    Heading {
        /// 1 to 6, from `<h1>`…`<h6>`.
        level: u8,
        /// The heading's text.
        text: Inline,
    },
    /// A paragraph.
    Paragraph(Inline),
    /// One `<li>` item.
    Bullet(Inline),
    /// The rows of a `<table class="help-keys">`.
    Keys(Vec<KeyRow>),
}

/// One row of the key table: the chord(s), then what they do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRow {
    /// The key column.
    pub keys: Inline,
    /// The description column.
    pub action: Inline,
}

/// Inline text split into styled runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    /// The runs in reading order; whitespace is already collapsed.
    pub runs: Vec<Run>,
}

impl Inline {
    /// The text as drawn, without styles.
    pub fn text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }

    /// Whether there is nothing to draw.
    pub fn is_empty(&self) -> bool {
        self.runs.iter().all(|run| run.text.is_empty())
    }
}

/// One run of inline text with the marks that apply to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// The run's text.
    pub text: String,
    /// `<strong>`/`<b>`.
    pub bold: bool,
    /// `<em>`/`<i>`.
    pub italic: bool,
    /// `<code>`: monospace with an inline-code background.
    pub mono: bool,
    /// `<kbd>`: a monospace keycap with its own background.
    pub keycap: bool,
}

/// The parsed page for `locale_id`, parsed once and kept for later frames.
pub fn page(locale_id: &str) -> Arc<HelpPage> {
    static PAGES: OnceLock<Mutex<HashMap<String, Arc<HelpPage>>>> = OnceLock::new();
    let pages = PAGES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut pages = pages.lock().unwrap_or_else(|poison| poison.into_inner());
    pages.entry(locale_id.to_owned()).or_insert_with(|| Arc::new(parse(lmdv_i18n::help_page(locale_id)))).clone()
}

/// One catalog message's inline HTML (`<code>`, `<kbd>`, `<b>`, …) as runs,
/// parsed once per message.
///
/// The start page's lead, tips and hint are written with the help pages' small
/// vocabulary (`empty.tip1` has a `<code>`, `empty.tip3` and `empty.hint` have
/// `<kbd>`s), so they draw with the same keycap and code styling (H-01/H-03).
/// The message is the cache key: a language change hands in another string.
pub fn message_inline(html: &'static str) -> Arc<Inline> {
    static MESSAGES: OnceLock<Mutex<HashMap<&'static str, Arc<Inline>>>> = OnceLock::new();
    let messages = MESSAGES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut messages = messages.lock().unwrap_or_else(|poison| poison.into_inner());
    messages.entry(html).or_insert_with(|| Arc::new(parse_inline(html))).clone()
}

/// [`parse`] for a bare inline message, with no block wrapper.
fn parse_inline(html: &str) -> Inline {
    match parse(&format!("<p>{html}</p>")).blocks.into_iter().next() {
        Some(Block::Paragraph(inline)) => inline,
        _ => Inline::default(),
    }
}

/// Parses the help pages' HTML subset into blocks.
///
/// The parser is deliberately forgiving: tags it does not know are skipped,
/// text outside a block becomes a paragraph, and an unclosed block still
/// reaches the page. It exists for the six reviewed pages, not for arbitrary
/// web HTML.
pub fn parse(html: &str) -> HelpPage {
    let mut blocks = Vec::new();
    let mut open: Option<Open> = None;
    let mut style = Style::default();
    let mut table: Option<Vec<KeyRow>> = None;
    let mut cells: Option<Vec<Inline>> = None;
    let mut rest = html;

    while let Some(token) = next_token(&mut rest) {
        match token {
            Token::Other => {}
            Token::Text(raw) => push_text(&mut open, raw, style),
            Token::Start { name } => {
                if let Some(level) = heading_level(name) {
                    finish_open(&mut open, &mut blocks);
                    style = Style::default();
                    open = Some(Open::Heading { level, builder: InlineBuilder::default() });
                } else if tag_is(name, "p") {
                    finish_open(&mut open, &mut blocks);
                    style = Style::default();
                    open = Some(Open::Paragraph(InlineBuilder::default()));
                } else if tag_is(name, "li") {
                    finish_open(&mut open, &mut blocks);
                    style = Style::default();
                    open = Some(Open::Bullet(InlineBuilder::default()));
                } else if tag_is(name, "table") {
                    finish_open(&mut open, &mut blocks);
                    table = Some(Vec::new());
                } else if tag_is(name, "tr") {
                    finish_cell(&mut open, &mut cells);
                    cells = Some(Vec::new());
                } else if tag_is(name, "td") || tag_is(name, "th") {
                    finish_cell(&mut open, &mut cells);
                    style = Style::default();
                    open = Some(Open::Cell(InlineBuilder::default()));
                } else if tag_is(name, "br") {
                    if open.is_none() {
                        open = Some(Open::Paragraph(InlineBuilder::default()));
                    }
                    if let Some(builder) = open.as_mut().map(Open::builder_mut) {
                        builder.push_break();
                    }
                } else if tag_is(name, "strong") || tag_is(name, "b") {
                    style.bold = style.bold.saturating_add(1);
                } else if tag_is(name, "em") || tag_is(name, "i") {
                    style.italic = style.italic.saturating_add(1);
                } else if tag_is(name, "code") {
                    style.code = style.code.saturating_add(1);
                } else if tag_is(name, "kbd") {
                    style.keycap = style.keycap.saturating_add(1);
                }
            }
            Token::End(name) => {
                if heading_level(name).is_some() || tag_is(name, "p") || tag_is(name, "li") {
                    finish_open(&mut open, &mut blocks);
                } else if tag_is(name, "td") || tag_is(name, "th") {
                    finish_cell(&mut open, &mut cells);
                } else if tag_is(name, "tr") {
                    finish_cell(&mut open, &mut cells);
                    if let Some(row_cells) = cells.take()
                        && let Some(rows) = table.as_mut()
                    {
                        push_key_row(rows, row_cells);
                    }
                } else if tag_is(name, "table") {
                    finish_cell(&mut open, &mut cells);
                    if let Some(rows) = table.take()
                        && !rows.is_empty()
                    {
                        blocks.push(Block::Keys(rows));
                    }
                } else if tag_is(name, "strong") || tag_is(name, "b") {
                    style.bold = style.bold.saturating_sub(1);
                } else if tag_is(name, "em") || tag_is(name, "i") {
                    style.italic = style.italic.saturating_sub(1);
                } else if tag_is(name, "code") {
                    style.code = style.code.saturating_sub(1);
                } else if tag_is(name, "kbd") {
                    style.keycap = style.keycap.saturating_sub(1);
                }
            }
        }
    }

    finish_open(&mut open, &mut blocks);
    if let Some(rows) = table.take()
        && !rows.is_empty()
    {
        blocks.push(Block::Keys(rows));
    }
    HelpPage { blocks }
}

/// What an open block is collecting text for.
enum Open {
    Heading { level: u8, builder: InlineBuilder },
    Paragraph(InlineBuilder),
    Bullet(InlineBuilder),
    Cell(InlineBuilder),
}

impl Open {
    fn builder_mut(&mut self) -> &mut InlineBuilder {
        match self {
            Self::Heading { builder, .. } | Self::Paragraph(builder) | Self::Bullet(builder) | Self::Cell(builder) => {
                builder
            }
        }
    }
}

fn finish_open(open: &mut Option<Open>, blocks: &mut Vec<Block>) {
    match open.take() {
        Some(Open::Heading { level, builder }) => {
            let inline = builder.finish();
            if !inline.is_empty() {
                blocks.push(Block::Heading { level, text: inline });
            }
        }
        Some(Open::Paragraph(builder)) => {
            let inline = builder.finish();
            if !inline.is_empty() {
                blocks.push(Block::Paragraph(inline));
            }
        }
        Some(Open::Bullet(builder)) => {
            let inline = builder.finish();
            if !inline.is_empty() {
                blocks.push(Block::Bullet(inline));
            }
        }
        // A cell closes in its own row; a stray one carries no block.
        Some(Open::Cell(_)) | None => {}
    }
}

fn finish_cell(open: &mut Option<Open>, cells: &mut Option<Vec<Inline>>) {
    if let Some(Open::Cell(builder)) = open.take()
        && let Some(cells) = cells.as_mut()
    {
        cells.push(builder.finish());
    }
}

fn push_key_row(rows: &mut Vec<KeyRow>, cells: Vec<Inline>) {
    let mut cells = cells.into_iter();
    let keys = cells.next().unwrap_or_default();
    let action = cells.next().unwrap_or_default();
    if !keys.is_empty() || !action.is_empty() {
        rows.push(KeyRow { keys, action });
    }
}

fn push_text(open: &mut Option<Open>, raw: &str, style: Style) {
    if raw.trim().is_empty() && open.is_none() {
        return;
    }
    if open.is_none() {
        *open = Some(Open::Paragraph(InlineBuilder::default()));
    }
    if let Some(builder) = open.as_mut().map(Open::builder_mut) {
        builder.push_text(raw, style);
    }
}

/// The inline marks that are open at the current point.
#[derive(Clone, Copy, Debug, Default)]
struct Style {
    bold: u32,
    italic: u32,
    code: u32,
    keycap: u32,
}

/// Accumulates runs, collapsing whitespace as an HTML renderer would.
#[derive(Default)]
struct InlineBuilder {
    runs: Vec<Run>,
}

impl InlineBuilder {
    fn push_text(&mut self, raw: &str, style: Style) {
        let mut buf = String::new();
        let mut space = false;
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '&' {
                if let Some(decoded) = decode_entity(&mut chars) {
                    if space {
                        buf.push(' ');
                        space = false;
                    }
                    buf.push(decoded);
                } else {
                    if space {
                        buf.push(' ');
                        space = false;
                    }
                    buf.push('&');
                }
                continue;
            }
            if ch.is_whitespace() {
                space = true;
                continue;
            }
            if space {
                buf.push(' ');
                space = false;
            }
            buf.push(ch);
        }
        if space {
            buf.push(' ');
        }
        self.push_run(buf, style);
    }

    fn push_break(&mut self) {
        self.push_run("\n".to_owned(), Style::default());
    }

    fn push_run(&mut self, text: String, style: Style) {
        if text.is_empty() {
            return;
        }
        let mut text = text;
        if let Some(last) = self.runs.last()
            && last.text.ends_with([' ', '\n'])
            && text.starts_with(' ')
        {
            let drop = text.len() - text.trim_start_matches(' ').len();
            text.drain(..drop);
        }
        if text.is_empty() {
            return;
        }
        let run = Run {
            text,
            bold: style.bold > 0,
            italic: style.italic > 0,
            mono: style.code > 0 || style.keycap > 0,
            keycap: style.keycap > 0,
        };
        match self.runs.last_mut() {
            Some(last) if same_style(last, &run) => last.text.push_str(&run.text),
            _ => self.runs.push(run),
        }
    }

    fn finish(mut self) -> Inline {
        for run in &mut self.runs {
            if run.text.chars().all(char::is_whitespace) {
                run.text.clear();
            }
        }
        if let Some(first) = self.runs.iter_mut().find(|run| !run.text.is_empty()) {
            first.text = first.text.trim_start_matches([' ', '\n', '\t']).to_owned();
        }
        if let Some(last) = self.runs.iter_mut().rev().find(|run| !run.text.is_empty()) {
            last.text = last.text.trim_end_matches([' ', '\n', '\t']).to_owned();
        }
        self.runs.retain(|run| !run.text.is_empty());
        Inline { runs: self.runs }
    }
}

fn same_style(a: &Run, b: &Run) -> bool {
    a.bold == b.bold && a.italic == b.italic && a.mono == b.mono && a.keycap == b.keycap
}

/// Decodes `&name;`, `&#NNN;` and `&#xHH;`; `None` leaves the `&` literal.
fn decode_entity(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<char> {
    let mut name = String::new();
    let look = chars.clone();
    let mut closed = false;
    for ch in look {
        if ch == ';' {
            closed = true;
            break;
        }
        if ch.is_whitespace() || ch == '&' || ch == '<' || name.len() >= 32 {
            return None;
        }
        name.push(ch);
    }
    if !closed || name.is_empty() {
        return None;
    }
    let value = entity_char(&name)?;
    for _ in 0..=name.chars().count() {
        chars.next();
    }
    Some(value)
}

fn entity_char(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "laquo" => '«',
        "raquo" => '»',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "middot" => '·',
        "bull" => '•',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "euro" => '€',
        _ => {
            let number = name.strip_prefix('#')?;
            let n = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            if n == 0 || n > 0x10ffff || (0xd800..=0xdfff).contains(&n) {
                return None;
            }
            char::from_u32(n)?
        }
    })
}

/// One token of the help pages' HTML.
enum Token<'a> {
    Start { name: &'a str },
    End(&'a str),
    Text(&'a str),
    Other,
}

fn next_token<'a>(rest: &mut &'a str) -> Option<Token<'a>> {
    if rest.is_empty() {
        return None;
    }
    if rest.starts_with("<!--") {
        let end = rest.find("-->").map(|index| index + 3).unwrap_or(rest.len());
        *rest = &rest[end..];
        return Some(Token::Other);
    }
    if rest.starts_with('<') {
        if let Some(close) = rest.find('>') {
            let raw = rest[1..close].trim();
            *rest = &rest[close + 1..];
            if let Some(name) = raw.strip_prefix('/') {
                return Some(Token::End(name.trim()));
            }
            if raw.starts_with('!') || raw.starts_with('?') {
                return Some(Token::Other);
            }
            let body = raw.trim_end_matches('/').trim_end();
            let end = body.find(char::is_whitespace).unwrap_or(body.len());
            return Some(Token::Start { name: &body[..end] });
        }
        // A `<` with no `>` is ordinary text (a pasted page could contain it).
        let all = *rest;
        *rest = "";
        return Some(Token::Text(all));
    }
    match rest.find('<') {
        Some(0) => Some(Token::Other),
        Some(index) => {
            let text = &rest[..index];
            *rest = &rest[index..];
            Some(Token::Text(text))
        }
        None => {
            let text = *rest;
            *rest = "";
            Some(Token::Text(text))
        }
    }
}

fn tag_is(name: &str, wanted: &str) -> bool {
    name.eq_ignore_ascii_case(wanted)
}

fn heading_level(name: &str) -> Option<u8> {
    let mut chars = name.chars();
    if !chars.next()?.eq_ignore_ascii_case(&'h') {
        return None;
    }
    let rest: String = chars.collect();
    let level: u8 = rest.parse().ok()?;
    (1..=6).contains(&level).then_some(level)
}

/// The full-help modal: `None` unless [`HelpView::Full`] is open.
pub fn full_help_dialog(state: &WindowState, cx: &mut Cx<WindowState>, kit: &Kit, layer: &mut Vec<El>) {
    if state.help_view() != Some(HelpView::Full) {
        return;
    }
    let c = &kit.c;
    let [width, height] = cx.layout_size("window-body").unwrap_or([1100.0, 760.0]);
    let panel_width = (width - 48.0).clamp(HELP_MIN_WIDTH, HELP_WIDTH);
    let body_max = (height - 170.0).clamp(140.0, HELP_BODY_MAX);
    let page = page(lmdv_i18n::locale_id());
    // OI-231: the key tables redraw from the user's shortcut overrides.
    let overrides = state.shared().prefs().key_overrides.clone();

    let scrim = el()
        .key(HELP_SCRIM)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(c.scrim)
        .a11y_hidden()
        .on_press(|state: &mut WindowState| state.close_help());

    let header = row()
        .key("help-full-header")
        .w_full()
        .h(52.0)
        .px(20.0)
        .gap(10.0)
        .center_y()
        .child(icon(&crate::icons::HELP, 20.0).color(c.icon_muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(lmdv_i18n::t!("help.title"))
                        .key(HELP_TITLE)
                        .role("heading")
                        .level(1)
                        .font(TextStyle { line_height: 22.0, ..kit.ty.ui_medium })
                        .color(c.text_base)
                        .w_full(),
                )
                .child(
                    text(lmdv_i18n::t!("start.version", "version" => env!("CARGO_PKG_VERSION")))
                        .key(HELP_VERSION)
                        .font(kit.ty.small)
                        .color(c.text_muted)
                        .w_full(),
                ),
        )
        .child(
            IconButton::new(kit.glyph.close)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Regular)
                .label(lmdv_i18n::t!("help.close"))
                .help(lmdv_i18n::t!("help.close"))
                .on_press(|state: &mut WindowState| state.close_help())
                .build(kit)
                .key(HELP_CLOSE),
        );

    let body = col()
        .key(HELP_BODY)
        .w_full()
        .max_h(body_max)
        .min_h(0.0)
        .px(20.0)
        .pb(14.0)
        .focusable(true)
        .no_focus_ring()
        .autofocus()
        .scroll(ScrollSpec { stick_bottom: false })
        .child(blocks_column(&page, panel_width - 40.0, kit, &overrides));

    // H-04: the About/links footer. The repository and the MIT license open
    // in the system's browser (`Tx::open_url`, the app's only external-open
    // path); the version is the same string the header and start page show.
    let about = row()
        .key(HELP_ABOUT)
        .w_full()
        .px(20.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .child(icon(&crate::icons::APP, 16.0).color(c.icon_muted).a11y_hidden())
        .child(text("lmdv").font(kit.ty.small_medium).color(c.text_muted))
        .child(
            text(lmdv_i18n::t!("start.version", "version" => env!("CARGO_PKG_VERSION")))
                .key(HELP_ABOUT_VERSION)
                .font(kit.ty.small)
                .color(c.text_faint),
        )
        .child(row().grow(1.0))
        .child(help_link(lmdv_i18n::t!("help.repository"), HELP_REPOSITORY, HELP_REPOSITORY_URL, kit))
        .child(help_link(format!("{} (MIT)", lmdv_i18n::t!("help.license")), HELP_LICENSE, HELP_LICENSE_URL, kit));

    let panel = col()
        .key(HELP_PANEL)
        .w(panel_width)
        .max_h(height - 32.0)
        .radius(10.0)
        .fill(c.layer_01)
        .border(1.0, c.border_strong)
        .shadow(12.0, 40.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.30 })
        .preserve_focus_on_press(true)
        .child(header)
        .child(el().key("help-full-rule").w_full().h(1.0).fill(c.border_muted))
        .child(body)
        .child(el().key("help-full-about-rule").w_full().h(1.0).fill(c.border_muted))
        .child(about);

    let centred =
        col().key("help-full-layer").absolute(0.0, 0.0).w_full().h_full().py(24.0).px(24.0).items_center().child(panel);
    let root = el()
        .key(HELP_KEY)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .role("dialog")
        .label(lmdv_i18n::t!("help.title"))
        .focusable(true)
        .no_focus_ring()
        .modal_tx(false, |state: &mut WindowState, _| state.close_help())
        .child(scrim)
        .child(centred);
    layer.push(root);
}

/// One external link in the About row: a link-role button that hands its URL
/// to the system's browser. Headless runs record the request instead of opening
/// anything (`Runtime::take_url_requests`).
fn help_link(label: impl Into<String>, key: &str, url: &str, kit: &Kit) -> El {
    let target = url.to_owned();
    let notice_url = target.clone();
    Button::new(label.into())
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |state: &mut WindowState, tx: &mut Tx| {
            if let Err(error) = tx.open_url(&target) {
                state.notice(lmdv_i18n::t!("msg.openFailed", "name" => notice_url.clone(), "err" => error));
            }
        })
        .build(kit)
        .key(key)
        .role("link")
}

fn blocks_column(page: &HelpPage, content_width: f32, kit: &Kit, overrides: &ShortcutOverrides) -> El {
    let mut column = col().key("help-full-content").w_full().gap(8.0);
    let mut section = 0usize;
    for (index, block) in page.blocks.iter().enumerate() {
        match block {
            Block::Heading { level, text: inline } => {
                section += 1;
                column = column.child(
                    inline_el(inline, heading_font(*level, kit), kit.c.text_base, kit)
                        .key(format!("help-section-{section}"))
                        .role("heading")
                        .level(u32::from(*level))
                        .w_full()
                        .pt(if section > 1 { 10.0 } else { 0.0 }),
                );
            }
            Block::Paragraph(inline) => {
                column = column.child(
                    inline_el(inline, kit.ty.ui, kit.c.text_base, kit).key(format!("help-block-{index}")).w_full(),
                );
            }
            Block::Bullet(inline) => {
                column = column.child(
                    row()
                        .key(format!("help-block-{index}"))
                        .w_full()
                        .gap(8.0)
                        .items_start()
                        .child(text("•").font(kit.ty.small).color(kit.c.text_faint).a11y_hidden())
                        .child(inline_el(inline, kit.ty.ui, kit.c.text_base, kit).grow(1.0).min_w(0.0)),
                );
            }
            Block::Keys(rows) => {
                column = column.child(key_table(index, rows, content_width, kit, overrides));
            }
        }
    }
    column
}

fn key_table(index: usize, rows: &[KeyRow], content_width: f32, kit: &Kit, overrides: &ShortcutOverrides) -> El {
    let key_width = (content_width * 0.38).clamp(104.0, 240.0);
    let mut table = col().key(format!("help-block-{index}")).w_full().gap(6.0);
    for (row_index, KeyRow { keys, action }) in rows.iter().enumerate() {
        let keys = effective_key_inline(keys, overrides);
        table = table.child(
            row()
                .key(format!("help-key-{index}-{row_index}"))
                .w_full()
                .gap(12.0)
                .items_start()
                .child(inline_el(&keys, kit.ty.ui, kit.c.text_muted, kit).w(key_width).shrink())
                .child(inline_el(action, kit.ty.ui, kit.c.text_base, kit).grow(1.0).min_w(0.0)),
        );
    }
    table
}

/// Redraws one key-table column from the command's effective chord (OI-231).
///
/// A run of `<kbd>` caps joined by `+` is one chord; other plain runs separate
/// several chords in a row. When that chord belongs to a command the user
/// customized, its caps are replaced with the override and the `+` separators
/// keep their original styling. A chord with no command (a reader key such as
/// `j`) or no override keeps the shipped spelling — the documented fallback.
/// A command's later chords are dropped because one override leaves it with a
/// single binding.
fn effective_key_inline(keys: &Inline, overrides: &ShortcutOverrides) -> Inline {
    if overrides.is_empty() {
        return keys.clone();
    }
    let mut drawn: Vec<Run> = Vec::with_capacity(keys.runs.len());
    let mut redrawn: Vec<&'static str> = Vec::new();
    let mut last_separator: Option<usize> = None;
    let mut index = 0;
    while index < keys.runs.len() {
        if !keys.runs[index].keycap {
            if keys.runs[index].text.trim() != "+" {
                last_separator = Some(drawn.len());
            }
            drawn.push(keys.runs[index].clone());
            index += 1;
            continue;
        }
        let start = index;
        let mut chord = String::new();
        let mut cap_style: Option<Run> = None;
        let mut plus_style: Option<Run> = None;
        while index < keys.runs.len() {
            let run = &keys.runs[index];
            if run.keycap {
                if !chord.is_empty() {
                    chord.push('+');
                }
                chord.push_str(&run.text);
                cap_style = Some(run.clone());
                index += 1;
            } else if run.text.trim() == "+" {
                plus_style = Some(run.clone());
                index += 1;
            } else {
                break;
            }
        }
        match crate::commands::effective_chord(&chord, overrides) {
            Some((id, effective)) if !redrawn.contains(&id) => {
                redrawn.push(id);
                last_separator = None;
                let cap = cap_style.expect("the group has at least one keycap");
                let separator = plus_style.unwrap_or(Run {
                    text: "+".to_owned(),
                    bold: false,
                    italic: false,
                    mono: false,
                    keycap: false,
                });
                for (position, name) in effective.split('+').enumerate() {
                    if position > 0 {
                        drawn.push(separator.clone());
                    }
                    let mut run = cap.clone();
                    run.text = name.to_owned();
                    drawn.push(run);
                }
            }
            Some(_) => {
                // Another chord of an already redrawn command: drop it and the
                // separator before it, since the override has one chord.
                if let Some(at) = last_separator.take() {
                    drawn.truncate(at);
                }
            }
            None => {
                drawn.extend(keys.runs[start..index].iter().cloned());
                last_separator = None;
            }
        }
    }
    Inline { runs: drawn }
}

fn heading_font(level: u8, kit: &Kit) -> TextStyle {
    let (size, weight) = match level {
        1 => (20.0, 650.0),
        2 => (17.0, 620.0),
        3 => (15.0, 600.0),
        _ => (13.0, 600.0),
    };
    TextStyle { size, weight, line_height: size * 1.35, ..kit.ty.ui_medium }
}

/// Draws one inline as a wrapping text with styled byte ranges.
pub(crate) fn inline_el(inline: &Inline, font: TextStyle, color: Color, kit: &Kit) -> El {
    let content = inline.text();
    let mut spans = Vec::new();
    let mut offset = 0;
    for run in &inline.runs {
        let start = offset;
        offset += run.text.len();
        let end = offset;
        if end == start {
            continue;
        }
        let mut span = Span::new(start, end);
        if run.bold {
            span = span.weight(600.0);
        }
        if run.italic {
            span = span.italic();
        }
        if run.mono || run.keycap {
            span = span.mono();
        }
        if run.keycap {
            span = span.bg(kit.c.layer_02, 2.5).color(kit.c.text_base);
        } else if run.mono {
            span = span.bg(kit.c.layer_02, 2.0);
        }
        spans.push(span);
    }
    text(content).spans(spans).font(font).color(color).wrap_anywhere()
}

#[cfg(test)]
mod tests {
    use lmdv_core::Prefs;

    use super::*;

    fn key_table_row(html: &str) -> Inline {
        let page = parse(html);
        match page.blocks.first() {
            Some(Block::Keys(rows)) => rows[0].keys.clone(),
            other => panic!("expected a key table: {other:?}"),
        }
    }

    #[test]
    fn oi231_an_override_redraws_a_help_keycap() {
        let keys = key_table_row(
            "<table class=\"help-keys\"><tr><td><kbd>Ctrl</kbd>+<kbd>S</kbd></td><td>Save</td></tr></table>",
        );
        assert_eq!(keys.text(), "Ctrl+S");

        let mut overrides = ShortcutOverrides::new();
        overrides.insert("file.save".into(), "Ctrl+Alt+S".into());
        let redrawn = effective_key_inline(&keys, &overrides);
        assert_eq!(redrawn.text(), "Ctrl+Alt+S");
        assert!(
            redrawn.runs.iter().filter(|run| run.keycap).map(|run| run.text.as_str()).eq(["Ctrl", "Alt", "S"]),
            "every cap is still a keycap: {:?}",
            redrawn.runs
        );
        // The shipped default is the fallback until the user customizes it.
        assert_eq!(effective_key_inline(&keys, &ShortcutOverrides::new()).text(), "Ctrl+S");
    }

    #[test]
    fn oi231_a_multi_chord_row_keeps_only_the_effective_binding() {
        let keys = key_table_row(
            "<table class=\"help-keys\"><tr><td><kbd>Ctrl</kbd>+<kbd>R</kbd> / <kbd>F5</kbd></td><td>Reload</td></tr></table>",
        );
        let mut overrides = ShortcutOverrides::new();
        overrides.insert("file.reload".into(), "Ctrl+Alt+R".into());
        assert_eq!(effective_key_inline(&keys, &overrides).text(), "Ctrl+Alt+R");
    }

    #[test]
    fn oi231_the_full_help_dialog_draws_the_override_keycap() {
        lmdv_i18n::with_locale("en", || {
            let temp = tempfile::TempDir::new().unwrap();
            let mut state = WindowState::new(crate::test_support::shared(&temp));
            let mut overrides = ShortcutOverrides::new();
            overrides.insert("file.save".into(), "Ctrl+Alt+S".into());
            state.shared().set_prefs(Prefs { key_overrides: overrides, ..Prefs::default() });
            state.open_help(HelpView::Full);

            let mut runtime = rune::Runtime::new(state, crate::view::view, (1100.0, 760.0), rune::Env::new(false, 2.0));
            runtime.frame(0.0);
            assert!(
                runtime.elements().iter().any(|element| element.text.as_deref() == Some("Ctrl+Alt+S")),
                "the help table draws the override: {:#?}",
                runtime.elements()
            );
        });
    }
}
