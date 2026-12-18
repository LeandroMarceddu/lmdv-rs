//! Rune renderer for the Rune-free [`lmdv_md::MdDoc`] model.
//!
//! [`render`] is a pure function of the document, the reading theme and the
//! caller-supplied resolvers: it touches no window, tab or app state. The app
//! wraps the result in its article viewport; exports can reuse the same tree or
//! read [`lmdv_md`] directly.
//!
//! What the tree carries:
//!
//! * every top-level block gets its `block_spans[i].key` (`b{index}`);
//! * headings also get `h{heading_index}` so an outline jump targets the
//!   heading itself, not the block wrapper (ARCHITECTURE_DETAIL §5.3);
//! * footnote entries are `fn-{label}`; inline references are links to
//!   `fn:{label}`, so the app scrolls the matching entry;
//! * in-document links are their destination as written (`#id`, `./file.md`);
//!   the app resolves fragments through [`lmdv_md::MdDoc::resolve_heading`];
//! * table/front-matter/callout/footnote/TOC parts carry stable sub-keys.
//!
//! Interaction stays in the app. Links become clickable only through
//! [`RenderOptions::link_wire`], a `Rc<dyn Fn(El) -> El>` the app builds once
//! from `El::on_link` for its own state type (Rune's handler is generic over
//! the app state, so a plain `Fn(&str)` cannot be attached here). Task
//! checkboxes take [`RenderOptions::task_control_wire`] on the real checkbox
//! control ([`RenderOptions::task_wire`] remains for row-level use), and the
//! `<details>` cards take [`RenderOptions::details`] plus the same link wire
//! with a `details:` key.
//! A [`RenderWires::block`] wire wraps every top-level block with the
//! [`BlockRef`] the app needs to turn a preview double-click or a right-click
//! into a source line (E-04/E-35): the block's key and source lines, plus the
//! inline text exactly as drawn, split per text element so a clicked word maps
//! back to its own source occurrence.
//!
//! Parity rows: M-01–M-34 and R-02/R-25/R-26 (reading surface and copy).
//!
//! # Highlights
//!
//! Find matches, the current match and the `--line` line are painted through
//! [`RenderOptions::highlights`]: each [`Highlight`] is a source byte range with
//! a [`HighlightKind`], mapped to the drawn text through the block's inline
//! [`lmdv_md::SourceMap`] and painted as a paint-only [`rune::TextHighlight`].
//! Nothing is reshaped, selected or copied differently, so a highlight can move
//! every frame without moving a line. A source range that crosses blocks is
//! split into one highlight per block; overlapping ranges paint the strongest
//! kind once ([`HighlightKind::Current`] over [`HighlightKind::Find`] over
//! [`HighlightKind::Line`]).
//!
//! # What stays outside the renderer
//!
//! * **Click-to-source and selection-to-source** — the mapping data is in
//!   `MdDoc`; the app wires it through [`RenderWires::block`] (P3-04c).
//! * **Table action bar and copy-as-table** — the renderer hands every table's
//!   key, source range and drawn cells to [`RenderWires::table`]; the app draws
//!   the hover/focus bar, the full-window preview and the TSV copy above this
//!   tree (M-06, X-16). The table itself, its sticky header and alignment are
//!   here.
//! * **Full-window media preview** — the renderer hands every drawn picture
//!   and supported diagram to [`RenderWires::media`] as a [`MediaRef`]; the app
//!   adds the open affordance, the modal stage and its pan/zoom (V-01–V-10).
//!   The media's own markup stays this renderer's.
//! * **Media playback and subtitle tracks** — a caller-supplied
//!   [`MediaResolver`] may return a native Rune [`rune::Player`] for a block
//!   `<video>`/`<audio>`, which the renderer draws with `El::video`; without one
//!   (or when the player fails) video/audio stay placeholder cards with
//!   `media:<src>`. The resolver also receives the element's local subtitle
//!   and caption `<track>` descriptions through
//!   [`MediaResolver::set_subtitle_tracks`] and answers the active cue text at
//!   the player's current time through [`MediaResolver::active_subtitle`];
//!   the renderer draws active cues below the video frame (M-27/M-28).
//! * **Link policy and opening** — the tree only reports destinations; the app
//!   resolves relative paths, fragments and refused network paths (M-30/M-31).
//!   An HTML image map's `<area>` hit boxes come through
//!   [`RenderWires::area`] (L-12); SVG `<a>`/`xlink:href` links are ordinary
//!   link runs inside the SVG group.
//! * **`<details>` bodies after a blank line** — `lmdv-md` ends the HTML block at
//!   the blank line, so those blocks are ordinary document blocks outside the
//!   card; the HTML inside one block is a real card (M-22 partial).

#![forbid(unsafe_code)]

mod block;
mod html;
mod inline;
mod math;
mod parts;
mod table;
mod theme;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use lmdv_md::MdDoc;
use rune::El;
use rune_kit::markdown::MarkdownStyle;

pub use math::{MathImage, MathResolver, NoMath};
pub use rune::InlineImage;
pub use table::table_refs;
pub use theme::{
    COLOR_TOKENS, CalloutPaint, DocLabels, DocTheme, MAX_THEME_TOKENS, SPACING_TOKENS, color_token, is_kit_color,
    is_kit_metric, kit_color_token, kit_metric_bounds, kit_metric_token, set_color_token, set_kit_color_token,
    set_kit_metric_token, set_spacing_token, spacing_token,
};

/// The article root's key. The app may wrap it in its own scroll viewport.
pub const DOC_KEY: &str = "doc";
/// The front-matter card's key.
pub const FRONT_MATTER_KEY: &str = "front-matter";
/// The generated footnotes section's key.
pub const FOOTNOTES_KEY: &str = "footnotes";
/// The generated table-of-contents navigation's key.
pub const TOC_KEY: &str = "toc";
/// How far a reveal keeps a match from a horizontal scroller's edges, in points.
///
/// The original's `revealSideways` keeps a 40 px margin before centring the
/// match in a wide table or code block (R-19); Rune reveals with the scroller's
/// own `scroll_margin`, so the renderer sets this on those viewports.
pub const HORIZONTAL_REVEAL_MARGIN: f32 = 40.0;

/// The key of the heading whose index is `index` in `MdDoc::headings`.
pub fn heading_key(index: usize) -> String {
    format!("h{index}")
}

/// The key of a footnote entry, from its label.
pub fn footnote_key(label: &str) -> String {
    format!("fn-{label}")
}

/// The link destination an inline footnote reference reports.
pub fn footnote_link(label: &str) -> String {
    format!("fn:{label}")
}

/// The link destination that toggles a `<details>`/front-matter card.
pub fn details_toggle(key: &str) -> String {
    format!("details:{key}")
}

/// The paint key of the highlight at `index` passed to
/// [`RenderOptions::highlights`].
///
/// A key survives memo reuse and reaches `Tx::scroll_into_view` and
/// `Tx::scroll_center`, so the app can reveal the current find match (OI-081)
/// without measuring text itself.
pub fn highlight_key(index: usize) -> String {
    format!("hl-{index}")
}

/// The link destination that copies a code block's source.
///
/// `key` is the block's position in [`lmdv_md::MdDoc::code_texts`] (M-13): the
/// renderer numbers every code block in drawing order, so nested, duplicated
/// and raw-HTML blocks each copy their own text.
pub fn copy_code_link(key: &str) -> String {
    format!("copy-code:{key}")
}

/// The link destination that asks the OS to open a media file.
pub fn media_link(src: &str) -> String {
    format!("media:{src}")
}

/// The link destination that selects a subtitle/caption track by its raw index
/// in the media element's `<track>` list.
pub fn subtitle_track_link(src: &str, index: usize) -> String {
    format!("subtitle-track:{src}:{index}")
}

/// Hands the renderer a picture for an image source.
///
/// The app resolves the path against the document folder and its path policy
/// (M-24–M-31) and returns a decoded [`rune::Image`] from its image cache.
/// `None` means missing (M-25): the renderer draws the alt text and the source
/// in the broken-image style.
pub trait ImageResolver {
    /// The picture for `src`, with `alt` and `title` as written.
    fn resolve(&self, src: &str, alt: &str, title: &str) -> Option<rune::Image>;
}

/// An [`ImageResolver`] that has no pictures: every image is its placeholder.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoImages;

impl ImageResolver for NoImages {
    fn resolve(&self, _src: &str, _alt: &str, _title: &str) -> Option<rune::Image> {
        None
    }
}

/// One `<track>` subtitle or caption description on a block `<video>`/`<audio>`.
///
/// The renderer keeps only tracks whose `kind` is absent, `subtitles` or
/// `captions`, and passes their source and metadata to
/// [`MediaResolver::set_subtitle_tracks`] unchanged. The resolver owns local
/// path resolution and loading (M-24/M-28).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtitleTrack {
    /// The `src` attribute as written in the document.
    pub src: String,
    /// The `kind` attribute, empty when absent.
    pub kind: String,
    /// The `srclang` attribute, empty when absent.
    pub language: String,
    /// The `label` attribute, empty when absent.
    pub label: String,
    /// Whether the boolean `default` attribute is present.
    pub default: bool,
}

/// An inline style inside a subtitle cue (WebVTT/SRT markup).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtitleStyle {
    Bold,
    Italic,
    Underline,
}

/// One styled byte range inside a [`SubtitleCue::text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtitleSpan {
    pub range: Range<usize>,
    pub style: SubtitleStyle,
}

/// The horizontal alignment of a subtitle cue (WebVTT `align`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtitleAlign {
    Left,
    Center,
    Right,
}

/// One active subtitle cue: its plain text, inline styling and placement
/// settings from the WebVTT cue settings.
#[derive(Clone, Debug, PartialEq)]
pub struct SubtitleCue {
    /// Cue text in source order (plain text; styling is in `spans`).
    pub text: String,
    /// Styled byte ranges in `text`.
    pub spans: Vec<SubtitleSpan>,
    /// Horizontal alignment; default centered.
    pub align: SubtitleAlign,
    /// Vertical placement as a percentage of the video frame (0 top, 100
    /// bottom); `None` uses the renderer's default bottom placement.
    pub line_percent: Option<f32>,
    /// Horizontal anchor as a percentage of the frame width (0 left, 100
    /// right); `None` follows `align`.
    pub position_percent: Option<f32>,
    /// Cue box width as a percentage of the frame width; `None` uses full width.
    pub size_percent: Option<f32>,
}

impl SubtitleCue {
    /// A centered, unstyled cue with default placement.
    pub fn plain(text: String) -> Self {
        Self {
            text,
            spans: Vec::new(),
            align: SubtitleAlign::Center,
            line_percent: None,
            position_percent: None,
            size_percent: None,
        }
    }
}

/// Hands the renderer a native player for a block `<video>`/`<audio>` source.
///
/// The app resolves `src` against the document folder and its path policy
/// (M-24–M-31) and returns a [`rune::Player`] it owns (so playback state lives
/// with the window, not the renderer). The renderer only reads the player's
/// state and natural size to decide whether to draw it. `None` means no player
/// is available: the renderer keeps the existing placeholder card and its
/// “Open externally” chip.
///
/// Subtitle and caption `<track>` children travel through the default methods
/// below, so a resolver that only plays media keeps the empty defaults.
pub trait MediaResolver {
    /// The player for `src`, or `None` to keep the placeholder card.
    fn player(&self, src: &str, kind: MediaKind) -> Option<rune::Player>;

    /// The subtitle/caption tracks attached to the block media `media_src`.
    ///
    /// Called while building the media card each time the video/audio is
    /// drawn; the resolver may cache its local track loads per source.
    fn set_subtitle_tracks(&self, _media_src: &str, _tracks: &[SubtitleTrack]) {}

    /// The active subtitle cue texts for `media_src` at `time_secs`, in cue
    /// order. Kept for resolvers that only return plain text; the renderer
    /// uses [`MediaResolver::active_subtitle_cues`] for styling and placement.
    fn active_subtitle(&self, _media_src: &str, _time_secs: f64) -> Vec<String> {
        Vec::new()
    }

    /// The active styled subtitle cues for `media_src` at `time_secs`, in cue
    /// order. The default wraps non-empty [`MediaResolver::active_subtitle`]
    /// lines in plain centered cues, so a resolver can implement either method.
    fn active_subtitle_cues(&self, media_src: &str, time_secs: f64) -> Vec<SubtitleCue> {
        self.active_subtitle(media_src, time_secs)
            .into_iter()
            .filter(|text| !text.is_empty())
            .map(SubtitleCue::plain)
            .collect()
    }

    /// The raw index (into the track slice passed to
    /// [`MediaResolver::set_subtitle_tracks`]) of the currently active
    /// subtitle/caption track, when known. The renderer uses it to mark the
    /// selected track chip.
    fn selected_subtitle_track(&self, _media_src: &str) -> Option<usize> {
        None
    }
}

/// A [`MediaResolver`] with no players: every video/audio is its placeholder.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoMedia;

impl MediaResolver for NoMedia {
    fn player(&self, _src: &str, _kind: MediaKind) -> Option<rune::Player> {
        None
    }
}

/// One task checkbox the app may make live (M-07).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRef {
    /// The top-level block key.
    pub block: String,
    /// The item's index inside its list.
    pub item: usize,
    /// The state the source shows.
    pub checked: bool,
    /// The item's own text, trimmed and capped at 120 characters (M-07).
    pub label: String,
    /// The three source bytes of the `[ ]`/`[x]` marker, from the inline source
    /// map. Nested lists repeat `item`, so this is what lets the app locate the
    /// marker without guessing (OI-092); empty when the parser did not map it.
    pub source: std::ops::Range<usize>,
}

/// What a [`Highlight`] paints, and how strongly it wins an overlap.
///
/// [`Current`](Self::Current) is the match the app is on, [`Find`](Self::Find)
/// the other matches, [`Landing`](Self::Landing) the heading a jump just landed
/// on, and [`Line`](Self::Line) the `--line` source line. In one overlapping
/// region the strongest kind paints once, so a current match inside a find match
/// reads as one current highlight, never a muddled blend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HighlightKind {
    /// A neutral source-line tint (`--line`, scroll-spy).
    Line,
    /// The heading a jump just landed on (O-10's landing flash).
    Landing,
    /// A find match.
    Find,
    /// The current find match: the strongest kind.
    Current,
}

impl HighlightKind {
    /// How strongly this kind paints over another overlapping kind.
    pub(crate) fn priority(self) -> u8 {
        match self {
            Self::Line => 0,
            Self::Landing => 1,
            Self::Find => 2,
            Self::Current => 3,
        }
    }
}

/// One source byte range to paint behind the drawn text.
///
/// The range is in [`lmdv_md::MdDoc::source`], end exclusive. It is mapped
/// through each block's inline source map, so a range that crosses blocks, or
/// covers Markdown markers (`**`, the URL of a link), paints only the text those
/// bytes produced. Zero-length ranges, ranges with no mapped text, and ranges
/// past the source are ignored. An inline formula or picture maps to the box it
/// draws, its TeX or syntax included; a link's destination paints the link's
/// label; a front-matter key or value paints its drawn text; and a heading's
/// bytes also paint the generated TOC label copied from them (OI-127).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Highlight {
    /// The source bytes to paint.
    pub range: std::ops::Range<usize>,
    /// What the range means.
    pub kind: HighlightKind,
}

impl Highlight {
    /// A highlight of `range` with `kind`.
    pub fn new(range: impl Into<std::ops::Range<usize>>, kind: HighlightKind) -> Self {
        Self { range: range.into(), kind }
    }
}

/// Wraps a text element that holds links; the app attaches `on_link`.
///
/// Rune's `El::on_link` is generic over the app state, so the renderer cannot
/// name `Fn(&str)` directly. Build one wire per window, not per frame, from a
/// stateless closure; the renderer disables per-block memoisation while a wire
/// is set:
///
/// ```ignore
/// let wire: lmdv_render::LinkWire = Rc::new(|e| {
///     e.on_link(|state: &mut WindowState, url: &str, tx: &mut rune::Tx| {
///         state.open_link(url, tx);
///     })
/// });
/// let opts = RenderOptions::new(width, &style, &math, &images).link_wire(wire);
/// ```
pub type LinkWire = Rc<dyn Fn(El) -> El>;
/// Wraps a task checkbox row; the app attaches row-level behavior.
pub type TaskWire = Rc<dyn Fn(El, &TaskRef) -> El>;
/// Wraps the real task checkbox control (not its row); the app attaches its
/// press and Space/Enter handlers here, so a tree has one checkbox per item
/// and no transparent overlay is needed (OI-091).
pub type TaskControlWire = Rc<dyn Fn(El, &TaskRef) -> El>;
/// Wraps a top-level block with the source-mapping [`BlockRef`] the app's
/// double-click and context-menu handlers read (E-04, E-35).
pub type BlockWire = Rc<dyn Fn(El, &BlockRef) -> El>;
/// Wraps one drawn GFM table with the [`TableRef`] the app's action bar and
/// preview read (M-06, X-16, V-11–V-18); the element is the table as drawn,
/// including its horizontal scroll viewport when it is wider than the column.
pub type TableWire = Rc<dyn Fn(El, &TableRef) -> El>;
/// Wraps one drawn image or Mermaid diagram with the [`MediaRef`] the app's
/// lightbox reads (V-01–V-10); the element is the media as drawn, so the wire
/// only adds the app's open handler.
pub type MediaWire = Rc<dyn Fn(El, &MediaRef) -> El>;
/// Wraps one image-map `<area>` with the [`AreaRef`] the app's link handler
/// reads (L-12). The element is the transparent hit box drawn over the picture;
/// the wire adds the press that opens the area's destination.
pub type AreaWire = Rc<dyn Fn(El, &AreaRef) -> El>;

/// How an image map's `<area>` describes its region (L-12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AreaShape {
    /// `shape="rect"`: `coords="x1,y1,x2,y2"`.
    Rect,
    /// `shape="circle"`: `coords="x,y,r"`.
    Circle,
    /// `shape="poly"`: `coords="x1,y1,x2,y2,…"`.
    Poly,
    /// `shape="default"` or no shape: the whole picture.
    Default,
}

/// One `<area>` of an HTML image map, for the app's link handler (L-12).
///
/// The element handed to [`AreaWire`] is the area's **bounding box** drawn over
/// the picture: `rect` and `default` are exact, while `circle` and `poly` use
/// the box around their points because Rune has no shaped hit region. The
/// [`coords`](Self::coords) and [`shape`](Self::shape) are the source's own, so
/// a future precise hit test has the geometry. `source` is in the image's
/// intrinsic pixels; [`hit_box`](Self::hit_box) is the drawn rectangle in points.
#[derive(Clone, Debug, PartialEq)]
pub struct AreaRef {
    /// The top-level block's stable key (`b{index}`).
    pub block: String,
    /// The `<map name>` the area belongs to.
    pub map: String,
    /// The destination as written (a script URL never gets this far).
    pub dest: String,
    /// The area's alternative text, or its destination when it has none.
    pub alt: String,
    /// The area's shape.
    pub shape: AreaShape,
    /// The source `coords`, in the image's intrinsic pixels.
    pub coords: Vec<f32>,
    /// The drawn hit box, relative to the picture's top-left, in points.
    pub hit_box: [f32; 4],
}

/// What kind of media a [`MediaRef`] names, or what a [`MediaResolver`] is
/// asked to play.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    /// A block image, resolved through [`ImageResolver`].
    Image,
    /// A supported Mermaid diagram.
    Diagram,
    /// A block `<video>`, played through [`MediaResolver`].
    Video,
    /// A block `<audio>`, played through [`MediaResolver`].
    Audio,
}

/// One drawn image or Mermaid diagram, for the app's full-window preview
/// (V-01–V-10).
///
/// Every block image the resolver answered and every supported Mermaid diagram
/// gets one. A missing/broken image and a diagram left as source never do, so
/// the app's open handler exists only where there is something to show. The
/// element handed to the wire is exactly the article's, which keeps a tree
/// without a wire byte-identical to one whose wire returns its element.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaRef {
    /// The top-level block's stable key (`b{index}`).
    pub block: String,
    /// The top-level block's index in [`lmdv_md::MdDoc::blocks`].
    pub index: usize,
    /// Whether this is a raster picture or a vector diagram.
    pub kind: MediaKind,
    /// The picture's resolved source URL, or the diagram's Mermaid source.
    pub source: String,
    /// The image's alt text as written; empty for a diagram.
    pub alt: String,
    /// The content's natural width: image pixels, or the diagram's laid-out
    /// points at the article width.
    pub width: f32,
    /// The content's natural height.
    pub height: f32,
    /// The block's first source line, 0-based.
    pub line: usize,
    /// The line after the block's last source line, 0-based.
    pub end_line: usize,
}

/// One GFM table cell as the renderer drew it, for the app's preview (V-17).
///
/// [`text`](Self::text) is what the cell draws; inline markup disappears, a
/// formula keeps its TeX, and objects that draw no text contribute nothing.
/// [`links`](Self::links) name the drawn runs that are links and their
/// destinations, so the preview can follow them; [`task`](Self::task) records a
/// task checkbox, which the preview shows as an inert glyph.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableCell {
    /// The cell's drawn text, whitespace collapsed.
    pub text: String,
    /// The link runs inside [`text`](Self::text), in byte offsets.
    pub links: Vec<TableLink>,
    /// A task checkbox in the cell and its state (`true` checked).
    pub task: Option<bool>,
}

impl TableCell {
    /// A plain cell with no links or task checkbox.
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), links: Vec::new(), task: None }
    }
}

/// One link drawn inside a [`TableCell`] (V-17).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableLink {
    /// The link's byte range in [`TableCell::text`].
    pub range: std::ops::Range<usize>,
    /// The destination as written.
    pub dest: String,
}

/// One GFM table as the renderer drew it, for the app's action bar, preview and
/// spreadsheet copy (M-06, X-16).
///
/// Every table the article draws gets one, including tables nested in lists and
/// quotes; [`block`](Self::block) and [`index`](Self::index) name the top-level
/// block it sits in, and [`source`](Self::source) is the table's own source
/// range, so two tables in one quote stay distinct. The cells are the drawn
/// cells, one per column in reading order; each row is padded to
/// [`columns`](Self::columns) with empty cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableRef {
    /// The top-level block's stable key (`b{index}`).
    pub block: String,
    /// The top-level block's index in [`lmdv_md::MdDoc::blocks`].
    pub index: usize,
    /// The table's own source byte range, end exclusive.
    pub source: std::ops::Range<usize>,
    /// The table header row's 0-based source line.
    pub line: usize,
    /// The line after the table's last source line, 0-based.
    pub end_line: usize,
    /// One alignment per column, as the delimiter row wrote it.
    pub align: Vec<lmdv_md::Align>,
    /// The header cells, one per column (empty cells when the table has no
    /// header row).
    pub head: Vec<TableCell>,
    /// The body rows' cells, one entry per cell.
    pub rows: Vec<Vec<TableCell>>,
    /// The column count (header and body rows agree).
    pub columns: usize,
}

/// One drawn inline text inside a top-level block, for preview→source mapping.
///
/// The app reads the text a double-click selected from
/// `Tx::text_selection()` (`SelectedText::key`, `range`, `len`, `text`) and
/// matches it to one of these to find the word's offset in [`BlockRef::text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewText {
    /// The text element's own key. A heading keeps its `h{n}`; every other
    /// text gets a window-unique, block-scoped key (`b{i}-text-{index}`), so
    /// two identical keyless texts stay distinct (E-35).
    pub key: Option<String>,
    /// The text's position among the block's drawn texts, in reading order.
    pub index: usize,
    /// The text's byte range in [`BlockRef::text`].
    pub range: std::ops::Range<usize>,
    /// The keys the renderer created between the block and this text, outermost
    /// first: a list item's `i{k}`, a table row's `row-{i}`/`head-row` and a
    /// cell's `c{column}`. They match components of `SelectedText::path()`.
    pub path: Vec<String>,
}

/// A top-level block as the renderer drew it (E-04/E-35, M-32).
///
/// The source lines come from [`lmdv_md::MdDoc::block_spans`]; the inline text
/// is the drawn text of the block in reading order, one text element after
/// another separated by a newline, so the app can count the occurrences of a
/// clicked word before its own offset exactly as the original does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockRef {
    /// The block's stable key (`b{index}`).
    pub key: String,
    /// The block's first source line, 0-based.
    pub line: usize,
    /// The line after the block's last source line, 0-based.
    pub end_line: usize,
    /// The block is fenced code: search its source as written.
    pub code: bool,
    /// The drawn inline text of the block, in reading order.
    pub text: String,
    /// The text elements that make up [`BlockRef::text`].
    pub texts: Vec<PreviewText>,
}

/// The closures that connect the pure tree to app state.
///
/// All are optional: without them the document is read-only, which is exactly
/// what export and the headless gates need.
#[derive(Clone, Default)]
pub struct RenderWires {
    /// The link handler.
    pub link: Option<LinkWire>,
    /// The task-checkbox row handler.
    pub task: Option<TaskWire>,
    /// The real task-checkbox control handler (preferred over `task`).
    pub task_control: Option<TaskControlWire>,
    /// The block wrapper that maps a preview click to its source line.
    pub block: Option<BlockWire>,
    /// The table wrapper that hands the app each drawn table's data (X-16).
    pub table: Option<TableWire>,
    /// The media wrapper that hands the app each image or diagram (V-01).
    pub media: Option<MediaWire>,
    /// The image-map wrapper that hands the app each `<area>` hit box (L-12).
    pub area: Option<AreaWire>,
}

impl std::fmt::Debug for RenderWires {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderWires")
            .field("link", &self.link.as_ref().map(|_| "…"))
            .field("task", &self.task.as_ref().map(|_| "…"))
            .field("task_control", &self.task_control.as_ref().map(|_| "…"))
            .field("block", &self.block.as_ref().map(|_| "…"))
            .field("table", &self.table.as_ref().map(|_| "…"))
            .field("media", &self.media.as_ref().map(|_| "…"))
            .field("area", &self.area.as_ref().map(|_| "…"))
            .finish()
    }
}

/// What one block build collects for a [`BlockWire`]: the drawn text with its
/// elements and the renderer-created key scope (list items, table cells).
#[derive(Debug, Default)]
pub(crate) struct PreviewBlock {
    pub(crate) text: String,
    pub(crate) texts: Vec<PreviewText>,
    pub(crate) scope: Vec<String>,
}

/// Which `<details>` cards are open, by key.
///
/// The front-matter card is [`FRONT_MATTER_KEY`]; an HTML `<details>` uses
/// `details:{block_key}:{hash}`, where the suffix identifies the element
/// within its block, so two sibling cards keep separate state.
pub trait DetailsState {
    /// Whether the card keyed `key` is open.
    fn is_open(&self, key: &str) -> bool;
}

/// Every card closed.
#[derive(Clone, Copy, Debug, Default)]
pub struct AllClosed;

impl DetailsState for AllClosed {
    fn is_open(&self, _key: &str) -> bool {
        false
    }
}

/// A source-keyed store of rendered Mermaid cards (E-06).
///
/// The renderer has no cache of its own: it asks the store for a diagram's
/// source, and only when the store misses does it call
/// `rune_kit::mermaid::try_render` (M-14). The app keys the store by the document's
/// appearance and clears it when that changes, so typing prose between two
/// diagrams neither rebuilds them nor makes them flash.
pub trait MermaidCache {
    /// The card last rendered for `source`, if any.
    fn get(&self, source: &str) -> Option<El>;
    /// Remembers `diagram` for `source`, evicting the oldest entry when full.
    fn put(&self, source: &str, diagram: El);
}

/// Everything the renderer needs beyond the document and theme.
pub struct RenderOptions<'a> {
    /// The reading column's content width in points, used for wide tables and
    /// image scaling.
    pub width: f32,
    /// The kit Markdown style used for Mermaid diagrams (its fields are
    /// crate-private at this rev, so all other tokens come from [`DocTheme`]).
    pub style: &'a MarkdownStyle,
    /// Formula images; [`NoMath`] shows the TeX instead.
    pub math: &'a dyn MathResolver,
    /// Document images; [`NoImages`] shows the missing-image placeholder.
    pub images: &'a dyn ImageResolver,
    /// Native block media players; [`NoMedia`] keeps the placeholder cards.
    pub media: &'a dyn MediaResolver,
    /// App handlers (links, task checkboxes, block source mapping).
    pub wires: RenderWires,
    /// E-06: rendered diagrams reused while their source and theme are
    /// unchanged; `None` renders every diagram on every build.
    pub mermaid: Option<&'a dyn MermaidCache>,
    /// Open `<details>` cards.
    pub details: Option<&'a dyn DetailsState>,
    /// Whether prose is selectable and copies as drawn (R-25, R-26).
    pub selectable: bool,
    /// Whether a GFM table's header row sticks to the top of the scroll viewport.
    pub sticky_tables: bool,
    /// The top inset a sticky table header keeps, in points.
    pub sticky_inset: f32,
    /// The display scale (`Env::scale`), used to choose a `srcset` candidate
    /// (M-26: a 2x candidate from 1.5x; otherwise the 1x one).
    pub scale: f32,
    /// Paint-only source ranges (find matches, the current match, `--line`).
    ///
    /// Empty by default, and empty means no highlight work at all. Set it with
    /// [`RenderOptions::highlights`]; the per-block memo version includes only
    /// the ranges that touch the block, so changing one match repaints the
    /// blocks it reaches and reuses the rest.
    pub highlights: Vec<Highlight>,
}

impl<'a> RenderOptions<'a> {
    /// The usual reading options: selectable prose and sticky table headers.
    pub fn new(
        width: f32,
        style: &'a MarkdownStyle,
        math: &'a dyn MathResolver,
        images: &'a dyn ImageResolver,
    ) -> Self {
        Self {
            width: width.max(1.0),
            style,
            math,
            images,
            media: &NoMedia,
            wires: RenderWires::default(),
            mermaid: None,
            details: None,
            selectable: true,
            sticky_tables: true,
            sticky_inset: 0.0,
            scale: 1.0,
            highlights: Vec::new(),
        }
    }

    /// Attaches the app's link handler.
    pub fn link_wire(mut self, wire: LinkWire) -> Self {
        self.wires.link = Some(wire);
        self
    }

    /// Attaches the app's task-checkbox row handler.
    pub fn task_wire(mut self, wire: TaskWire) -> Self {
        self.wires.task = Some(wire);
        self
    }

    /// Attaches the app's handler to each real task checkbox control, so the
    /// box itself takes the press and the keyboard (OI-091).
    pub fn task_control_wire(mut self, wire: TaskControlWire) -> Self {
        self.wires.task_control = Some(wire);
        self
    }

    /// Attaches the app's handler to each GFM table, with the table's key,
    /// source range and drawn cells (M-06, X-16).
    pub fn table_wire(mut self, wire: TableWire) -> Self {
        self.wires.table = Some(wire);
        self
    }

    /// Attaches the app's handler to each drawn image and Mermaid diagram
    /// (V-01–V-10), with its block, source, alt and natural size.
    pub fn media_wire(mut self, wire: MediaWire) -> Self {
        self.wires.media = Some(wire);
        self
    }

    /// Attaches the app's handler to each image-map `<area>` hit box (L-12).
    ///
    /// Without the wire no hit box is drawn, so a read-only tree (export, a
    /// headless gate) is unchanged by image maps.
    pub fn area_wire(mut self, wire: AreaWire) -> Self {
        self.wires.area = Some(wire);
        self
    }

    /// Attaches the app's native block-media resolver.
    ///
    /// Without one the default [`NoMedia`] keeps every `<video>`/`<audio>` as
    /// the placeholder card with its “Open externally” chip.
    pub fn media(mut self, media: &'a dyn MediaResolver) -> Self {
        self.media = media;
        self
    }

    /// Attaches the app's rendered-diagram cache (E-06).
    ///
    /// A source the cache already holds draws its saved card; the first sight
    /// of a source renders once and stores the card. The app clears the cache
    /// when the theme changes, so a stale colour never survives.
    pub fn mermaid(mut self, cache: &'a dyn MermaidCache) -> Self {
        self.mermaid = Some(cache);
        self
    }

    /// The `<details>` state to read; omitted means every card is closed.
    pub fn details(mut self, details: &'a dyn DetailsState) -> Self {
        self.details = Some(details);
        self
    }

    /// Replaces the paint-only highlights over source byte ranges.
    ///
    /// The usual call is `options.highlights([Highlight::new(range, kind)])`;
    /// an empty iterator turns highlighting off. Ranges are in document source
    /// bytes and may cross blocks. The highlight at index `i` is keyed
    /// [`highlight_key(i)`](highlight_key), which `Tx::scroll_into_view` accepts.
    pub fn highlights(mut self, highlights: impl IntoIterator<Item = Highlight>) -> Self {
        self.highlights = highlights.into_iter().collect();
        self
    }

    /// Whether the `<details>` card keyed `key` is open (closed without state).
    pub(crate) fn open_for(&self, key: &str) -> bool {
        self.details.is_some_and(|state| state.is_open(key))
    }
}

/// Renders `doc` as the reading column: front matter, every block in order, and
/// the generated footnotes.
///
/// Read-only trees are memoised per top-level block; the version covers the
/// document source, the theme fingerprint, the width bucket, the table options
/// and the highlights that touch the block, and wires disable memoisation so app
/// handlers never go stale.
pub fn render(doc: &MdDoc, theme: &DocTheme, opts: &RenderOptions<'_>) -> El {
    render_with(doc, theme, opts, None, None)
}

/// Renders only the top-level blocks in `range` from the **whole** `doc` model.
///
/// Additive to [`render`]: existing callers and `RenderOptions` are unchanged,
/// and `render` is exactly `render_bounded` with no bound. Footnote definitions
/// resolve against the whole model even when they live outside `range`
/// (OI-235), but the generated section only draws the footnotes referenced by
/// the shown blocks (OI-242); a slide with no references has no footnote
/// section. Code copy destinations still count every block, not just the shown
/// ones.
pub fn render_bounded(
    doc: &MdDoc,
    theme: &DocTheme,
    opts: &RenderOptions<'_>,
    range: impl Into<std::ops::Range<usize>>,
) -> El {
    render_with(doc, theme, opts, Some(range.into()), None)
}

/// Renders top-level blocks in `range` with a real source-byte bound (OI-243).
///
/// Additive to [`render_bounded`]: blocks whose source span starts at or after
/// `max_source` are omitted, and the boundary block whose span crosses
/// `max_source` has its rendered content truncated at a safe UTF-8 and inline
/// boundary. `max_source` is an absolute byte offset in [`MdDoc::source`].
/// Footnotes still resolve against the full model (OI-235) and are limited to
/// the notes referenced by the shown blocks (OI-242).
pub fn render_bounded_bytes(
    doc: &MdDoc,
    theme: &DocTheme,
    opts: &RenderOptions<'_>,
    range: impl Into<std::ops::Range<usize>>,
    max_source: usize,
) -> El {
    render_with(doc, theme, opts, Some(range.into()), Some(max_source))
}

/// The footnotes referenced by a bounded range's blocks (OI-242), including
/// notes referenced transitively inside a shown definition.
fn bounded_footnotes(doc: &MdDoc, range: &std::ops::Range<usize>) -> BTreeSet<String> {
    let mut labels = BTreeSet::new();
    let len = doc.blocks.len();
    let start = range.start.min(len);
    let end = range.end.min(len).max(start);
    for block in &doc.blocks[start..end] {
        if !matches!(block, lmdv_md::Block::FootnoteDefs) {
            block::collect_footnote_labels(block, &mut labels);
        }
    }
    let mut pending: Vec<String> = labels.iter().cloned().collect();
    while let Some(label) = pending.pop() {
        let Some(footnote) = doc.footnotes.iter().find(|footnote| footnote.label == label) else {
            continue;
        };
        let mut nested = BTreeSet::new();
        for block in &footnote.blocks {
            block::collect_footnote_labels(block, &mut nested);
        }
        for label in nested {
            if labels.insert(label.clone()) {
                pending.push(label);
            }
        }
    }
    labels
}

fn render_with(
    doc: &MdDoc,
    theme: &DocTheme,
    opts: &RenderOptions<'_>,
    block_range: Option<std::ops::Range<usize>>,
    source_limit: Option<usize>,
) -> El {
    use std::hash::{Hash, Hasher};
    // One pass over the source per view build identifies the document to the
    // per-block memos, so a parse that reuses revision 0 for changed text of the
    // same length still invalidates every block.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    doc.source.as_ref().hash(&mut hasher);
    let source_hash = hasher.finish();
    let footnote_filter = block_range.as_ref().map(|range| bounded_footnotes(doc, range));
    let r = block::Renderer {
        doc,
        theme,
        opts,
        source_hash,
        theme_hash: theme.fingerprint(),
        current_block: std::cell::Cell::new(usize::MAX),
        list_depth: std::cell::Cell::new(0),
        code_base: std::cell::Cell::new(0),
        preview: std::cell::RefCell::new(PreviewBlock::default()),
        html_maps: std::cell::RefCell::new((usize::MAX, Vec::new())),
        footnote_filter,
        source_limit,
    };
    r.article(block_range.as_ref())
}

/// A horizontal rule the width of the article, as the renderer draws one.
pub(crate) fn horizontal_rule(color: rune::Color) -> El {
    rune::rule(0.5, color).w_full().a11y_hidden()
}
