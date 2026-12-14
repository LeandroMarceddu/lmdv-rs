//! Persisted preferences: reader, theme, panels and editor.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The current preferences schema version.
pub const PREFS_SCHEMA: u32 = 1;

macro_rules! pref_enum {
    (
        $(#[$enum_meta:meta])*
        pub enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident => $wire:literal,
            )*
        }
    ) => {
        $(#[$enum_meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$variant_meta])* $variant, )*
        }

        impl $name {
            /// The wire spelling stored in JSON.
            pub const fn as_str(self) -> &'static str {
                match self { $( Self::$variant => $wire, )* }
            }

            /// Parses a wire spelling; unknown values are `None`.
            pub fn from_wire(value: &str) -> Option<Self> {
                match value { $( $wire => Some(Self::$variant), )* _ => None }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = Option::<String>::deserialize(deserializer)?;
                Ok(value.as_deref().and_then(Self::from_wire).unwrap_or_default())
            }
        }
    };
}

pref_enum! {
    /// The palette preference; `System` follows the OS scheme live.
    pub enum ThemePref {
        /// Follow the system light/dark setting.
        #[default]
        System => "system",
        Light => "light",
        Sepia => "sepia",
        Dark => "dark",
        Black => "black",
    }
}

pref_enum! {
    /// The reading font family.
    pub enum ReaderFont {
        #[default]
        Sans => "sans",
        Serif => "serif",
    }
}

pref_enum! {
    /// Reading line spacing.
    pub enum LineHeight {
        Compact => "compact",
        #[default]
        Normal => "normal",
        Relaxed => "relaxed",
    }
}

pref_enum! {
    /// Reading column width.
    pub enum ColumnWidth {
        Narrow => "narrow",
        #[default]
        Normal => "normal",
        Wide => "wide",
        Full => "full",
    }
}

pref_enum! {
    /// Side panel text size.
    pub enum SideSize {
        Small => "small",
        #[default]
        Normal => "normal",
        Large => "large",
    }
}

pref_enum! {
    /// Size of the toolbar's right-side buttons. `Small` keeps the classic look.
    pub enum ToolbarButtonSize {
        #[default]
        Small => "small",
        Regular => "regular",
        Large => "large",
    }
}

pref_enum! {
    /// Which editor layout to use, independent of the measured threshold.
    pub enum LargeFileMode {
        /// Switch to block mode only above the measured size threshold.
        #[default]
        Auto => "auto",
        /// Always use block mode.
        Block => "block",
    }
}

/// The most named bookmarks stored for one document (OI-245).
pub const BOOKMARKS_PER_DOCUMENT_MAX: usize = 64;

/// The longest bookmark label kept, in characters (OI-245).
pub const BOOKMARK_LABEL_MAX: usize = 120;

/// The allowed reader text sizes, in CSS pixels.
pub const SIZE_STEPS: [u16; 8] = [13, 14, 15, 16, 17, 18, 20, 22];

/// The reader text size used when no preference is stored.
pub const DEFAULT_READER_SIZE: u16 = 16;

/// The default file-browser pane width, also its minimum.
pub const LEFT_WIDTH_DEFAULT: u16 = 260;

/// The maximum file-browser pane width.
pub const LEFT_WIDTH_MAX: u16 = 560;

/// The default outline pane width, also its minimum.
pub const RIGHT_WIDTH_DEFAULT: u16 = 240;

/// The maximum outline pane width.
pub const RIGHT_WIDTH_MAX: u16 = 520;

/// Snaps a text size to the nearest allowed step. Ties choose the smaller step,
/// matching the original app.
pub fn snap_size(size: u16) -> u16 {
    SIZE_STEPS.iter().copied().min_by_key(|step| step.abs_diff(size)).unwrap_or(DEFAULT_READER_SIZE)
}

fn snap_size_f64(size: f64) -> u16 {
    if !size.is_finite() {
        return DEFAULT_READER_SIZE;
    }
    let mut best = SIZE_STEPS[0];
    for &step in &SIZE_STEPS {
        if (f64::from(step) - size).abs() < (f64::from(best) - size).abs() {
            best = step;
        }
    }
    best
}

fn deserialize_size<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    Ok(Option::<f64>::deserialize(deserializer)?.map_or(DEFAULT_READER_SIZE, snap_size_f64))
}

fn deserialize_left_width<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    let width = Option::<f64>::deserialize(deserializer)?;
    Ok(width.map_or(LEFT_WIDTH_DEFAULT, |width| clamp_width(width, LEFT_WIDTH_DEFAULT, LEFT_WIDTH_MAX)))
}

fn deserialize_right_width<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    let width = Option::<f64>::deserialize(deserializer)?;
    Ok(width.map_or(RIGHT_WIDTH_DEFAULT, |width| clamp_width(width, RIGHT_WIDTH_DEFAULT, RIGHT_WIDTH_MAX)))
}

fn clamp_width(width: f64, min: u16, max: u16) -> u16 {
    if !width.is_finite() {
        return min;
    }
    width.round().clamp(f64::from(min), f64::from(max)) as u16
}

fn deserialize_locale<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(value.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") { None } else { Some(trimmed.to_owned()) }
    }))
}

/// A stored value that also treats an explicit `null` as the default.
///
/// `#[serde(default)]` only fills *missing* fields; a hand-edited `prefs.json`
/// with `"key_overrides": null` should load as an empty set rather than fail,
/// like the other additive fields in this schema.
fn deserialize_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Per-command shortcut overrides (OI-225): command id → chord spelling.
///
/// Only commands the user has customized appear here; every other command keeps
/// its `CommandSpec::default_keys`. An empty value unbinds the command. The
/// map keeps its own serde default so an older `prefs.json` stays valid.
pub type ShortcutOverrides = BTreeMap<String, String>;

/// A user's edits to the active theme's colour and spacing tokens (OI-226).
///
/// This is a *derived* theme: it never mutates one of the four built-in
/// palettes. `colors` holds `#rrggbb`/`#rrggbbaa` strings keyed by the token
/// names `lmdv_render::theme::COLOR_TOKENS`; `spacing` holds finite point values
/// keyed by `SPACING_TOKENS`. Unknown keys and invalid values are ignored when
/// the appearance is derived and rejected on import, so a hand-edited store
/// cannot break a frame.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeEdit {
    #[serde(deserialize_with = "deserialize_or_default")]
    pub colors: BTreeMap<String, String>,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub spacing: BTreeMap<String, f32>,
}

impl ThemeEdit {
    /// Whether no token has been changed.
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty() && self.spacing.is_empty()
    }
}

/// Reader typography, from the `Aa` popover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderPrefs {
    #[serde(deserialize_with = "deserialize_size")]
    pub size: u16,
    pub font: ReaderFont,
    pub line_height: LineHeight,
    pub width: ColumnWidth,
    pub side_size: SideSize,
    /// Typewriter/focus reading mode: dim everything outside the active line
    /// and keep that line in the comfort band (OI-215). Off by default; an
    /// older `prefs.json` needs no schema bump.
    #[serde(default)]
    pub focus_mode: bool,
}

impl Default for ReaderPrefs {
    fn default() -> Self {
        Self {
            size: DEFAULT_READER_SIZE,
            font: ReaderFont::default(),
            line_height: LineHeight::default(),
            width: ColumnWidth::default(),
            side_size: SideSize::default(),
            focus_mode: false,
        }
    }
}

impl ReaderPrefs {
    /// Enforces the size steps and valid enums after a programmatic change.
    pub fn sanitize(&mut self) {
        self.size = snap_size(self.size);
    }

    /// Whether every value still equals the classic default look.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Global side-panel geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelPrefs {
    #[serde(deserialize_with = "deserialize_left_width")]
    pub left_width: u16,
    #[serde(deserialize_with = "deserialize_right_width")]
    pub right_width: u16,
    pub left_hidden: bool,
    pub right_hidden: bool,
}

impl Default for PanelPrefs {
    fn default() -> Self {
        Self {
            left_width: LEFT_WIDTH_DEFAULT,
            right_width: RIGHT_WIDTH_DEFAULT,
            left_hidden: false,
            right_hidden: false,
        }
    }
}

impl PanelPrefs {
    /// Clamps stored widths to the range the UI can actually use.
    pub fn sanitize(&mut self) {
        self.left_width = self.left_width.clamp(LEFT_WIDTH_DEFAULT, LEFT_WIDTH_MAX);
        self.right_width = self.right_width.clamp(RIGHT_WIDTH_DEFAULT, RIGHT_WIDTH_MAX);
    }
}

/// Editor behavior preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorPrefs {
    /// Spellcheck is on unless explicitly disabled.
    pub spellcheck: bool,
    pub large_file_mode: LargeFileMode,
    pub format_bar: bool,
}

impl Default for EditorPrefs {
    fn default() -> Self {
        Self { spellcheck: true, large_file_mode: LargeFileMode::Auto, format_bar: true }
    }
}

/// One saved tab set, in the on-disk shape shared with the app's workspace
/// model (OI-210). Kept here so `Prefs` can carry workspaces without the core
/// crate depending on `lmdv-app`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspacePref {
    pub name: String,
    pub paths: Vec<PathBuf>,
}

/// Named workspaces stored inside `prefs.json`, never in a separate store file.
///
/// Both fields carry `#[serde(default)]`: an older `prefs.json` loads as an
/// empty set. `schema` mirrors the app's `workspace` schema and is normalized
/// to 1 by the next save through the app's helpers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacePrefs {
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub workspaces: Vec<WorkspacePref>,
}

/// One named position inside a document (OI-245).
///
/// The position is stored separately from reading positions and is anchored to
/// the top-level block key plus the source byte range it had when created. The
/// app lowers title text and caps the label length.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmark {
    /// The user's name for the position.
    pub label: String,
    /// The top-level block key the bookmark points at (`b0`, `b1`, …).
    pub block_key: String,
    /// Start byte of the block's source range.
    pub start: usize,
    /// Exclusive end byte of the block's source range.
    pub end: usize,
}

impl Bookmark {
    /// Trims the label and drops control characters; empty labels are invalid.
    pub fn sanitize(&mut self) {
        self.label = self
            .label
            .chars()
            .filter(|ch| !ch.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(BOOKMARK_LABEL_MAX)
            .collect();
    }
}

/// Named bookmarks per document, keyed by the document's place key (file path
/// or `pasted:<id>`). Additive: an older `prefs.json` has none.
pub type BookmarkTable = BTreeMap<String, Vec<Bookmark>>;

/// The application preferences stored in `prefs.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Schema version; unknown fields are ignored by serde.
    pub schema: u32,
    pub theme: ThemePref,
    pub reader: ReaderPrefs,
    pub panels: PanelPrefs,
    /// Printing starts a new page at every heading 1.
    pub print_break_h1: bool,
    /// `None` follows the system locale; `sanitize` also maps `auto`/blank to
    /// `None`, so persisted values never mean "auto" as a string.
    #[serde(deserialize_with = "deserialize_locale")]
    pub locale: Option<String>,
    /// Session restore is an intentional extension and on by default.
    pub restore_session: bool,
    /// Size of the toolbar's right-side buttons.
    pub toolbar_buttons: ToolbarButtonSize,
    pub editor: EditorPrefs,
    /// UTC day (days since the Unix epoch) of the last ADR-029 release check.
    /// `None` means no check has ever been recorded. A failed check stamps the
    /// day too, so a daily launch costs at most one request.
    pub last_update_check_day: Option<u64>,
    /// Document paths awaiting a read (OI-206). Stored as plain paths so the
    /// core crate stays independent of the app's `ReadingQueue`; the app folds
    /// them into its ordered set when it loads preferences. Additive: an older
    /// `prefs.json` without the field deserializes to an empty queue.
    #[serde(default)]
    pub reading_queue: Vec<PathBuf>,
    /// Named tab sets (OI-210). Additive: an older `prefs.json` has none.
    #[serde(default)]
    pub workspaces: WorkspacePrefs,
    /// Custom keyboard chords by command id (OI-225). Additive: an older
    /// `prefs.json` has no overrides, so every command keeps its default.
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub key_overrides: ShortcutOverrides,
    /// Edits to the active theme's tokens (OI-226). `None` draws the unmodified
    /// built-in theme; editing creates this derived set without touching it.
    #[serde(default)]
    pub theme_edit: Option<ThemeEdit>,
    /// Named positions per document (OI-245). Independent of the reading
    /// position table; bounded and additive, so old files stay valid.
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub bookmarks: BookmarkTable,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            schema: PREFS_SCHEMA,
            theme: ThemePref::default(),
            reader: ReaderPrefs::default(),
            panels: PanelPrefs::default(),
            print_break_h1: false,
            locale: None,
            restore_session: true,
            toolbar_buttons: ToolbarButtonSize::Small,
            editor: EditorPrefs::default(),
            last_update_check_day: None,
            reading_queue: Vec::new(),
            workspaces: WorkspacePrefs::default(),
            key_overrides: ShortcutOverrides::new(),
            theme_edit: None,
            bookmarks: BookmarkTable::new(),
        }
    }
}

impl Prefs {
    /// The stored workspaces as plain `(name, paths)` pairs (OI-210).
    ///
    /// The app's pure workspace helpers live in `lmdv-app`, which the core
    /// crate cannot depend on. These accessors let it read and replace the
    /// stored set without either crate naming the other's types.
    pub fn workspace_entries(&self) -> Vec<(String, Vec<PathBuf>)> {
        self.workspaces.workspaces.iter().map(|entry| (entry.name.clone(), entry.paths.clone())).collect()
    }

    /// The schema carried by the stored workspace data.
    pub fn workspace_schema(&self) -> u32 {
        self.workspaces.schema
    }

    /// Replaces the stored workspaces from plain pairs.
    pub fn set_workspace_entries(&mut self, schema: u32, entries: Vec<(String, Vec<PathBuf>)>) {
        self.workspaces = WorkspacePrefs {
            schema,
            workspaces: entries.into_iter().map(|(name, paths)| WorkspacePref { name, paths }).collect(),
        };
    }

    /// The user's chord for `id`, when that command was customized (OI-225).
    pub fn shortcut(&self, id: &str) -> Option<&str> {
        self.key_overrides.get(id).map(String::as_str)
    }

    /// Stores a chord for `id`; an empty chord unbinds the command.
    pub fn set_shortcut(&mut self, id: impl Into<String>, chord: impl Into<String>) {
        self.key_overrides.insert(id.into(), chord.into());
    }

    /// Drops one command's override so it falls back to its default chords.
    pub fn clear_shortcut(&mut self, id: &str) -> bool {
        self.key_overrides.remove(id).is_some()
    }

    /// Drops every override so all commands use their default chords again.
    pub fn clear_shortcuts(&mut self) -> bool {
        let had = !self.key_overrides.is_empty();
        self.key_overrides.clear();
        had
    }

    /// Normalizes everything a hand-edited or older file could get wrong.
    pub fn sanitize(&mut self) {
        if self.schema == 0 {
            self.schema = PREFS_SCHEMA;
        }
        self.reader.sanitize();
        self.panels.sanitize();
        if let Some(locale) = self.locale.take() {
            let trimmed = locale.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                self.locale = None;
            } else {
                self.locale = Some(trimmed.to_owned());
            }
        }
        self.sanitize_bookmarks();
    }

    /// The most bookmarks one document may hold (OI-245).
    pub const fn bookmark_limit() -> usize {
        BOOKMARKS_PER_DOCUMENT_MAX
    }

    /// One document's bookmarks as plain tuples, so the app crate can read
    /// them without exporting the stored record type (OI-245).
    pub fn bookmark_entries(&self, key: &str) -> Vec<(String, String, usize, usize)> {
        self.bookmarks
            .get(key)
            .map(|list| {
                list.iter()
                    .map(|bookmark| (bookmark.label.clone(), bookmark.block_key.clone(), bookmark.start, bookmark.end))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replaces one document's bookmarks from plain tuples and sanitizes them.
    pub fn set_bookmark_entries(&mut self, key: &str, entries: Vec<(String, String, usize, usize)>) {
        if entries.is_empty() {
            self.bookmarks.remove(key);
            return;
        }
        self.bookmarks.insert(
            key.to_owned(),
            entries
                .into_iter()
                .map(|(label, block_key, start, end)| Bookmark { label, block_key, start, end })
                .collect(),
        );
        self.sanitize_bookmarks();
    }

    /// Trims labels, drops invalid entries and limits each document's list.
    pub fn sanitize_bookmarks(&mut self) {
        for list in self.bookmarks.values_mut() {
            for bookmark in list.iter_mut() {
                bookmark.sanitize();
            }
            list.retain(|bookmark| !bookmark.label.is_empty() && !bookmark.block_key.is_empty());
            list.truncate(BOOKMARKS_PER_DOCUMENT_MAX);
        }
        self.bookmarks.retain(|key, list| !key.is_empty() && !list.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn defaults_match_the_classic_look() {
        let prefs = Prefs::default();
        assert_eq!(prefs.schema, PREFS_SCHEMA);
        assert_eq!(prefs.theme, ThemePref::System);
        assert_eq!(prefs.reader.size, 16);
        assert_eq!(prefs.reader.font, ReaderFont::Sans);
        assert_eq!(prefs.reader.line_height, LineHeight::Normal);
        assert_eq!(prefs.reader.width, ColumnWidth::Normal);
        assert_eq!(prefs.reader.side_size, SideSize::Normal);
        assert!(!prefs.reader.focus_mode, "focus mode is opt-in");
        assert_eq!(prefs.panels.left_width, 260);
        assert_eq!(prefs.panels.right_width, 240);
        assert!(!prefs.panels.left_hidden);
        assert!(!prefs.panels.right_hidden);
        assert!(!prefs.print_break_h1);
        assert_eq!(prefs.locale, None);
        assert!(prefs.restore_session);
        assert_eq!(prefs.toolbar_buttons, ToolbarButtonSize::Small);
        assert_eq!(prefs.last_update_check_day, None);
        assert!(prefs.editor.spellcheck);
        assert_eq!(prefs.editor.large_file_mode, LargeFileMode::Auto);
        assert!(prefs.editor.format_bar);
        assert!(prefs.reading_queue.is_empty());
        assert!(prefs.key_overrides.is_empty(), "no command is overridden by default");
        assert_eq!(prefs.theme_edit, None, "the built-in theme is drawn until the user edits it");
    }

    #[test]
    fn empty_json_uses_every_default() {
        let prefs: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs, Prefs::default());
    }

    #[test]
    fn prefs_round_trip_through_json() {
        let prefs = Prefs {
            theme: ThemePref::Sepia,
            reader: ReaderPrefs {
                size: 20,
                font: ReaderFont::Serif,
                line_height: LineHeight::Relaxed,
                width: ColumnWidth::Wide,
                side_size: SideSize::Large,
                focus_mode: true,
            },
            panels: PanelPrefs { left_width: 400, right_hidden: true, ..PanelPrefs::default() },
            print_break_h1: true,
            locale: Some("it".into()),
            restore_session: false,
            toolbar_buttons: ToolbarButtonSize::Large,
            editor: EditorPrefs { spellcheck: false, format_bar: false, ..EditorPrefs::default() },
            ..Prefs::default()
        };

        let text = serde_json::to_string_pretty(&prefs).unwrap();
        let parsed: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, prefs);

        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["schema"], json!(PREFS_SCHEMA));
        assert_eq!(value["theme"], json!("sepia"));
        assert_eq!(value["reader"]["size"], json!(20));
        assert_eq!(value["reader"]["focus_mode"], json!(true));
        assert_eq!(value["toolbar_buttons"], json!("large"));
        assert_eq!(value["editor"]["large_file_mode"], json!("auto"));
    }

    #[test]
    fn old_json_without_toolbar_buttons_keeps_the_classic_size() {
        let prefs: Prefs = serde_json::from_str(r#"{"theme":"light","reader":{"size":20}}"#).unwrap();
        assert_eq!(prefs.theme, ThemePref::Light);
        assert_eq!(prefs.reader.size, 20);
        assert_eq!(
            prefs.toolbar_buttons,
            ToolbarButtonSize::Small,
            "an older prefs.json stays valid without a schema bump"
        );
        let round_trip: Prefs = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(round_trip, prefs);
    }

    #[test]
    fn unknown_enum_values_fall_back_to_defaults() {
        let prefs: Prefs = serde_json::from_str(
            r#"{
                "theme": "neon",
                "reader": {"font": "cursive", "line_height": "airy", "width": "enormous", "side_size": "huge"},
                "toolbar_buttons": "huge"
            }"#,
        )
        .unwrap();
        assert_eq!(prefs.toolbar_buttons, ToolbarButtonSize::Small);
        assert_eq!(prefs.theme, ThemePref::System);
        assert_eq!(prefs.reader.font, ReaderFont::Sans);
        assert_eq!(prefs.reader.line_height, LineHeight::Normal);
        assert_eq!(prefs.reader.width, ColumnWidth::Normal);
        assert_eq!(prefs.reader.side_size, SideSize::Normal);
    }

    #[test]
    fn null_values_fall_back_to_defaults() {
        let prefs: Prefs = serde_json::from_str(r#"{"theme": null, "reader": {"size": null, "font": null}}"#).unwrap();
        assert_eq!(prefs.theme, ThemePref::System);
        assert_eq!(prefs.reader.size, DEFAULT_READER_SIZE);
        assert_eq!(prefs.reader.font, ReaderFont::Sans);
    }

    #[test]
    fn reader_sizes_snap_on_deserialize_and_sanitize() {
        for (stored, snapped) in [
            (12.0, 13),
            (13.0, 13),
            (16.4, 16),
            (18.6, 18),
            (19.0, 18),
            (19.2, 20),
            (21.0, 20),
            (400.0, 22),
            (-2.0, 13),
        ] {
            let prefs: Prefs = serde_json::from_value(json!({"reader": {"size": stored}})).unwrap();
            assert_eq!(prefs.reader.size, snapped, "size {stored} should snap to {snapped}");
        }

        let mut reader = ReaderPrefs { size: 19, ..ReaderPrefs::default() };
        reader.sanitize();
        assert_eq!(reader.size, 18);
        reader.size = 2;
        reader.sanitize();
        assert_eq!(reader.size, 13);
        reader.size = 99;
        reader.sanitize();
        assert_eq!(reader.size, 22);
    }

    #[test]
    fn panel_widths_clamp_to_default_and_max() {
        let prefs: Prefs = serde_json::from_str(r#"{"panels": {"left_width": 9999, "right_width": 1}}"#).unwrap();
        assert_eq!(prefs.panels.left_width, LEFT_WIDTH_MAX);
        assert_eq!(prefs.panels.right_width, RIGHT_WIDTH_DEFAULT);

        let mut panels = PanelPrefs { left_width: 100, right_width: 900, ..PanelPrefs::default() };
        panels.sanitize();
        assert_eq!(panels.left_width, LEFT_WIDTH_DEFAULT);
        assert_eq!(panels.right_width, RIGHT_WIDTH_MAX);
    }

    #[test]
    fn the_reading_queue_defaults_to_empty_and_round_trips() {
        // An older prefs.json needs no schema bump: the field's serde default
        // keeps it valid (OI-206).
        let parsed: Prefs = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert!(parsed.reading_queue.is_empty());

        let prefs =
            Prefs { reading_queue: vec![PathBuf::from("a.md"), PathBuf::from("docs/b.md")], ..Prefs::default() };
        let text = serde_json::to_string(&prefs).unwrap();
        let parsed: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.reading_queue, prefs.reading_queue);
        assert_eq!(parsed, prefs);

        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["reading_queue"], json!(["a.md", "docs/b.md"]));
    }

    #[test]
    fn workspaces_default_to_empty_and_round_trip() {
        // OI-210: an older prefs.json has no workspaces at all.
        let parsed: Prefs = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(parsed.workspaces, WorkspacePrefs::default());
        assert!(parsed.workspaces.workspaces.is_empty());

        let prefs = Prefs {
            workspaces: WorkspacePrefs {
                schema: 1,
                workspaces: vec![WorkspacePref {
                    name: "Docs".into(),
                    paths: vec![PathBuf::from("a.md"), PathBuf::from("docs/b.md")],
                }],
            },
            ..Prefs::default()
        };
        let text = serde_json::to_string(&prefs).unwrap();
        let parsed: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed, prefs);
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["workspaces"]["schema"], json!(1));
        assert_eq!(value["workspaces"]["workspaces"][0]["name"], json!("Docs"));
    }

    #[test]
    fn the_update_stamp_defaults_to_never_and_round_trips() {
        let parsed: Prefs = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(parsed.last_update_check_day, None, "an older prefs.json needs no schema bump");

        let prefs = Prefs { last_update_check_day: Some(20_765), ..Prefs::default() };
        let text = serde_json::to_string(&prefs).unwrap();
        let parsed: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.last_update_check_day, Some(20_765));
        assert_eq!(parsed, prefs);
    }

    #[test]
    fn missing_reader_fields_keep_their_defaults() {
        let prefs: Prefs = serde_json::from_str(r#"{"reader": {"size": 20}}"#).unwrap();
        assert_eq!(prefs.reader.size, 20);
        assert_eq!(prefs.reader.font, ReaderFont::Sans);
        assert_eq!(prefs.reader.line_height, LineHeight::Normal);
        assert!(!prefs.reader.focus_mode, "an older reader block has focus mode off");
    }

    #[test]
    fn focus_mode_defaults_to_off_and_round_trips() {
        // OI-215: the flag is additive; old files stay valid without a bump.
        let old: Prefs = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert!(!old.reader.focus_mode);

        let prefs = Prefs { reader: ReaderPrefs { focus_mode: true, ..ReaderPrefs::default() }, ..Prefs::default() };
        let parsed: Prefs = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(parsed, prefs);
        assert!(parsed.reader.focus_mode);
    }

    #[test]
    fn locale_auto_and_blank_normalize_to_none() {
        let mut prefs = Prefs { locale: Some(" auto ".into()), ..Prefs::default() };
        prefs.sanitize();
        assert_eq!(prefs.locale, None);

        prefs.locale = Some("  ".into());
        prefs.sanitize();
        assert_eq!(prefs.locale, None);

        prefs.locale = Some(" it ".into());
        prefs.sanitize();
        assert_eq!(prefs.locale.as_deref(), Some("it"));

        let parsed: Prefs = serde_json::from_str(r#"{"locale": "auto"}"#).unwrap();
        assert_eq!(parsed.locale, None);
        let parsed: Prefs = serde_json::from_str(r#"{"locale": " it "}"#).unwrap();
        assert_eq!(parsed.locale.as_deref(), Some("it"));
    }

    #[test]
    fn schema_zero_is_upgraded_by_sanitize() {
        let mut prefs: Prefs = serde_json::from_str(r#"{"schema": 0}"#).unwrap();
        prefs.sanitize();
        assert_eq!(prefs.schema, PREFS_SCHEMA);
    }

    #[test]
    fn shortcut_overrides_default_to_empty_and_tolerate_null() {
        // OI-225: an older prefs.json needs no schema bump or migration.
        let old: Prefs = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert!(old.key_overrides.is_empty());
        let nulls: Prefs = serde_json::from_str(r#"{"key_overrides":null,"theme_edit":null}"#).unwrap();
        assert!(nulls.key_overrides.is_empty());
        assert_eq!(nulls.theme_edit, None);

        let mut prefs = Prefs::default();
        assert_eq!(prefs.shortcut("file.save"), None);
        prefs.set_shortcut("file.save", "Ctrl+Alt+S");
        assert_eq!(prefs.shortcut("file.save"), Some("Ctrl+Alt+S"));
        let text = serde_json::to_string(&prefs).unwrap();
        let mut round: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(round.key_overrides.get("file.save").map(String::as_str), Some("Ctrl+Alt+S"));
        assert!(round.clear_shortcut("file.save"));
        assert!(!round.clear_shortcut("file.save"));
        round.set_shortcut("a", "Ctrl+A");
        round.set_shortcut("b", "Ctrl+B");
        assert!(round.clear_shortcuts());
        assert!(round.key_overrides.is_empty());
        assert!(!round.clear_shortcuts());
    }

    #[test]
    fn derived_theme_persists_without_touching_the_builtins() {
        // OI-226: the derived set is additive and round-trips; an old store
        // stays valid with `theme_edit` missing.
        let old: Prefs = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(old.theme_edit, None);
        let prefs = Prefs {
            theme_edit: Some(ThemeEdit {
                colors: [("text".to_owned(), "#123456".to_owned())].into_iter().collect(),
                spacing: [("block_gap".to_owned(), 18.0)].into_iter().collect(),
            }),
            ..Prefs::default()
        };
        let text = serde_json::to_string_pretty(&prefs).unwrap();
        let round: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(round, prefs);
        let edit = round.theme_edit.unwrap();
        assert!(!edit.is_empty());
        assert_eq!(edit.colors.get("text").map(String::as_str), Some("#123456"));
        assert_eq!(edit.spacing.get("block_gap"), Some(&18.0));
    }

    #[test]
    fn bookmarks_are_additive_bounded_and_sanitize_labels() {
        // OI-245: an older prefs.json has no bookmarks and needs no schema bump.
        let old: Prefs = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert!(old.bookmark_entries("a.md").is_empty());
        let nulls: Prefs = serde_json::from_str(r#"{"bookmarks":null}"#).unwrap();
        assert!(nulls.bookmark_entries("a.md").is_empty());

        let mut prefs = Prefs::default();
        let entries: Vec<(String, String, usize, usize)> =
            (0..70).map(|i| (format!("  note {i}\u{7}  "), "b0".to_owned(), i, i + 1)).collect();
        prefs.set_bookmark_entries("a.md", entries);
        let stored = prefs.bookmark_entries("a.md");
        assert_eq!(stored.len(), BOOKMARKS_PER_DOCUMENT_MAX, "the per-document list is bounded");
        assert_eq!(stored[0].0, "note 0", "the label is trimmed and control characters are dropped");
        assert_eq!((stored[0].2, stored[0].3), (0, 1), "the source range is kept");

        let text = serde_json::to_string(&prefs).unwrap();
        let parsed: Prefs = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.bookmark_entries("a.md"), stored, "bookmarks round-trip through prefs.json");

        prefs.set_bookmark_entries("a.md", Vec::new());
        assert!(prefs.bookmark_entries("a.md").is_empty(), "an empty list drops the document entry");
    }

    #[test]
    fn enum_wire_names_round_trip() {
        for theme in [ThemePref::System, ThemePref::Light, ThemePref::Sepia, ThemePref::Dark, ThemePref::Black] {
            assert_eq!(ThemePref::from_wire(theme.as_str()), Some(theme));
        }
        assert_eq!(ThemePref::from_wire("neon"), None);
        assert_eq!(ThemePref::default().as_str(), "system");

        for size in [ToolbarButtonSize::Small, ToolbarButtonSize::Regular, ToolbarButtonSize::Large] {
            assert_eq!(ToolbarButtonSize::from_wire(size.as_str()), Some(size));
        }
        assert_eq!(ToolbarButtonSize::from_wire("huge"), None);
        assert_eq!(ToolbarButtonSize::default().as_str(), "small");
    }
}
