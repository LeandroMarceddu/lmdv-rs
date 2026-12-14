//! Pure logic for the live theme editor (OI-226).
//!
//! A user's edits live in [`lmdv_core::ThemeEdit`] inside `Prefs`, never in the
//! built-in palettes. This module snapshots the current `DocTheme` into that
//! plain, serializable shape, validates an imported shape, and applies a valid
//! edit to a *clone* the caller owns. There is no file I/O here — export and
//! import run on workers through [`crate::theme_io`].

use lmdv_core::ThemeEdit;
use lmdv_render::{MAX_THEME_TOKENS, color_token, set_color_token, set_spacing_token, spacing_token};
use rune::color;

pub use lmdv_render::{COLOR_TOKENS, DocTheme, SPACING_TOKENS};

/// The human label shown for a token in the editor. These are technical token
/// names rather than prose, so they stay stable across the six UI catalogs.
pub fn token_label(name: &str) -> &'static str {
    match name {
        "text" => "Body text",
        "muted" => "Muted text",
        "accent" => "Accent / links",
        "rule" => "Rules",
        "quote_rule" => "Quote rule",
        "code_bg" => "Inline code fill",
        "code_fill" => "Code block fill",
        "table_border" => "Table borders",
        "table_head_fill" => "Table header fill",
        "mark" => "Highlight fill",
        "radius" => "Corner radius",
        "block_gap" => "Block spacing",
        "list_indent" => "List indent",
        "list_gap" => "List item spacing",
        "inline_image_max_height" => "Inline image height",
        "image_max_width" => "Image max width",
        // Kit semantic colours (OI-232). Technical names stay stable across
        // the six UI catalogs, like the article tokens above.
        "page" => "Page background",
        "bg_base" => "Card background",
        "bg_deep" => "Deep background",
        "layer_01" => "Surface layer 1",
        "layer_02" => "Surface layer 2",
        "layer_03" => "Surface layer 3",
        "bg_accent" => "Accent fill",
        "text_base" => "Kit body text",
        "text_muted" => "Kit muted text",
        "text_faint" => "Kit faint text",
        "text_accent" => "Kit accent text",
        "icon_base" => "Base icon",
        "icon_muted" => "Muted icon",
        "icon_accent" => "Accent icon",
        "border_base" => "Base border",
        "border_strong" => "Strong border",
        "border_focus" => "Focus border",
        "success_fg" => "Success ink",
        "success_icon" => "Success icon",
        "warning_fg" => "Warning ink",
        "warning_icon" => "Warning icon",
        "danger_fg" => "Error ink",
        "danger_icon" => "Error icon",
        "info_fg" => "Info ink",
        "info_icon" => "Info icon",
        "kit_radius_xs" => "Control radius XS",
        "kit_radius_sm" => "Control radius S",
        "kit_radius_md" => "Control radius M",
        "kit_radius_lg" => "Control radius L",
        "kit_radius_xl" => "Control radius XL",
        "type_ui_size" => "UI text size",
        "type_small_size" => "Small text size",
        "type_body_size" => "Body text size",
        "type_mono_size" => "Monospace text size",
        _ => "Token",
    }
}

/// Whether `name` is an editable colour token.
pub fn is_color(name: &str) -> bool {
    COLOR_TOKENS.contains(&name)
}

/// Whether `name` is an editable spacing token.
pub fn is_spacing(name: &str) -> bool {
    SPACING_TOKENS.contains(&name)
}

/// The accepted point range for a spacing token, or `None` for an unknown name.
pub fn spacing_bounds(name: &str) -> Option<(f32, f32)> {
    match name {
        "radius" => Some((0.0, 40.0)),
        "block_gap" => Some((0.0, 80.0)),
        "list_indent" => Some((0.0, 120.0)),
        "list_gap" => Some((0.0, 80.0)),
        "inline_image_max_height" => Some((8.0, 400.0)),
        "image_max_width" => Some((100.0, 4000.0)),
        // OI-232: kit radii and type sizes, shared with `lmdv_render`.
        "kit_radius_xs" | "kit_radius_sm" | "kit_radius_md" | "kit_radius_lg" | "kit_radius_xl" => Some((0.0, 40.0)),
        "type_ui_size" | "type_small_size" | "type_body_size" | "type_mono_size" => Some((6.0, 40.0)),
        _ => None,
    }
}

/// A spacing value as the editor shows it: an integer when it is one.
pub fn format_token_value(value: f32) -> String {
    if (value - value.round()).abs() < f32::EPSILON { format!("{}", value.round() as i64) } else { format!("{value}") }
}

/// Captures the current values of every editable token, so the editor can show
/// the theme it is about to change and "Reset to built-in" has an exact shape.
pub fn snapshot(theme: &DocTheme) -> ThemeEdit {
    let mut edit = ThemeEdit::default();
    for name in COLOR_TOKENS {
        if let Some(hex) = color_token(theme, name) {
            edit.colors.insert((*name).to_owned(), hex.hex());
        }
    }
    for name in SPACING_TOKENS {
        if let Some(value) = spacing_token(theme, name) {
            edit.spacing.insert((*name).to_owned(), value);
        }
    }
    edit
}

/// Validates one colour value: `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn valid_color(value: &str) -> bool {
    color::hex(value).is_some()
}

/// Parses one spacing value: a finite number within the token's range.
pub fn valid_spacing(name: &str, value: f32) -> bool {
    spacing_bounds(name).is_some_and(|(min, max)| value.is_finite() && value >= min && value <= max)
}

/// Validates a whole edit, returning every problem it finds.
///
/// An empty edit is valid: it means "no customization", the built-in theme.
pub fn validate(edit: &ThemeEdit) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for (name, hex) in &edit.colors {
        if !is_color(name) {
            errors.push(format!("unknown colour token: {name}"));
        } else if !valid_color(hex) {
            errors.push(format!("{name}: invalid colour {hex:?}"));
        }
    }
    for (name, value) in &edit.spacing {
        if !is_spacing(name) {
            errors.push(format!("unknown spacing token: {name}"));
        } else if !valid_spacing(name, *value) {
            errors.push(format!("{name}: value out of range"));
        }
    }
    // OI-232: a derived edit is bounded so an imported file cannot grow a
    // frame's work without limit.
    if edit.colors.len() + edit.spacing.len() > MAX_THEME_TOKENS {
        errors.push(format!("too many theme tokens (max {MAX_THEME_TOKENS})"));
    }
    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

/// Applies the valid tokens of `edit` to `theme`, returning how many changed.
///
/// Invalid names/values are skipped rather than applied partially: imports are
/// validated first, but an older or hand-edited store can still be loaded, and
/// a bad token must never break a frame. The caller passes a clone of the
/// built-in theme, so the originals stay intact.
pub fn apply(theme: &mut DocTheme, edit: &ThemeEdit) -> usize {
    let mut applied = 0;
    for (name, hex) in &edit.colors {
        if let Some(parsed) = color::hex(hex)
            && set_color_token(theme, name, parsed)
        {
            applied += 1;
        }
    }
    for (name, value) in &edit.spacing {
        if valid_spacing(name, *value) && set_spacing_token(theme, name, *value) {
            applied += 1;
        }
    }
    applied
}

/// Parses and validates exported JSON. The result is ready to persist.
pub fn parse_import(text: &str) -> Result<ThemeEdit, String> {
    // A struct with all-default fields also deserializes from `[]`, which is
    // not a theme. Require an object so a wrong file is never silently accepted.
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("invalid theme JSON: {error}"))?;
    if !value.is_object() {
        return Err("a theme must be a JSON object".to_owned());
    }
    let edit: ThemeEdit = serde_json::from_value(value).map_err(|error| format!("invalid theme JSON: {error}"))?;
    match validate(&edit) {
        Ok(()) => Ok(edit),
        Err(errors) => Err(errors.join("; ")),
    }
}

/// Serializes an edit for Export JSON.
pub fn to_json(edit: &ThemeEdit) -> Result<String, String> {
    serde_json::to_string_pretty(edit).map_err(|error| error.to_string())
}

/// Updates one token in an edit from the editor's text field.
///
/// The caller keeps the theme's snapshot as the base, so a pending invalid
/// edit simply leaves the last good value in place.
pub fn set_token(edit: &mut ThemeEdit, name: &str, value: &str) -> Result<(), String> {
    if is_color(name) {
        if !valid_color(value) {
            return Err(format!("{name}: invalid colour"));
        }
        edit.colors.insert(name.to_owned(), value.to_owned());
        return Ok(());
    }
    if is_spacing(name) {
        let parsed = value.trim().parse::<f32>().map_err(|_| format!("{name}: not a number"))?;
        if !valid_spacing(name, parsed) {
            return Err(format!("{name}: value out of range"));
        }
        edit.spacing.insert(name.to_owned(), parsed);
        return Ok(());
    }
    Err(format!("unknown token: {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_of_a_builtin_is_valid_and_round_trips() {
        let builtin = DocTheme::neutral(false);
        let edit = snapshot(&builtin);
        assert_eq!(edit.colors.len(), COLOR_TOKENS.len());
        assert_eq!(edit.spacing.len(), SPACING_TOKENS.len());
        assert!(validate(&edit).is_ok(), "{edit:?}");
        let json = to_json(&edit).unwrap();
        let parsed = parse_import(&json).unwrap();
        assert_eq!(parsed, edit);
    }

    #[test]
    fn applying_a_derived_edit_does_not_mutate_the_builtin() {
        let builtin = DocTheme::neutral(false);
        let original = builtin.fingerprint();
        let mut edit = ThemeEdit::default();
        edit.colors.insert("text".into(), "#ff0000".into());
        edit.spacing.insert("block_gap".into(), 20.0);
        assert!(validate(&edit).is_ok());
        let mut derived = builtin.clone();
        assert_eq!(apply(&mut derived, &edit), 2);
        assert_eq!(derived.text.hex(), "#ff0000ff");
        assert_eq!(derived.block_gap, 20.0);
        assert_ne!(derived.fingerprint(), original);
        assert_eq!(builtin.fingerprint(), original, "the built-in theme is untouched");
    }

    #[test]
    fn import_rejects_unknown_tokens_bad_colours_and_bad_spacing() {
        assert!(parse_import("not json").is_err());
        assert!(parse_import("[]").is_err());
        assert!(parse_import(r##"{"colors":{"nope":"#ffffff"}}"##).unwrap_err().contains("unknown colour token"));
        assert!(parse_import(r#"{"colors":{"text":"red"}}"#).unwrap_err().contains("invalid colour"));
        assert!(parse_import(r#"{"spacing":{"radius":9999.0}}"#).unwrap_err().contains("out of range"));
        assert!(parse_import(r#"{"spacing":{"list_gap":-1.0}}"#).is_err());
        assert!(parse_import(r#"{"spacing":{"nope":1.0}}"#).unwrap_err().contains("unknown spacing token"));
        assert_eq!(parse_import(r##"{"colors":{"text":"#123"}}"##).unwrap().colors["text"], "#123");
        assert!(validate(&ThemeEdit::default()).is_ok(), "an empty edit is the built-in theme");
    }

    #[test]
    fn set_token_updates_only_valid_values() {
        let mut edit = ThemeEdit::default();
        assert!(set_token(&mut edit, "accent", "#ff0000").is_ok());
        assert_eq!(edit.colors["accent"], "#ff0000");
        assert!(set_token(&mut edit, "block_gap", "24").is_ok());
        assert_eq!(edit.spacing["block_gap"], 24.0);
        assert!(set_token(&mut edit, "block_gap", "wat").is_err());
        assert!(set_token(&mut edit, "block_gap", "9999").is_err());
        assert!(set_token(&mut edit, "accent", "red").is_err());
        assert!(set_token(&mut edit, "ghost", "#ffffff").is_err());
        assert!(validate(&edit).is_ok());
        assert_eq!(token_label("block_gap"), "Block spacing");
    }

    #[test]
    fn kit_tokens_round_trip_and_imports_are_bounded() {
        let builtin = DocTheme::neutral(false);
        let edit = snapshot(&builtin);
        assert!(lmdv_render::is_kit_color("bg_accent"));
        assert!(lmdv_render::is_kit_metric("type_ui_size"));
        assert_eq!(edit.colors.len(), COLOR_TOKENS.len());
        assert_eq!(edit.spacing.len(), SPACING_TOKENS.len());
        assert!(edit.colors.contains_key("bg_accent"));
        assert!(edit.spacing.contains_key("type_ui_size"));
        assert!(validate(&edit).is_ok(), "{edit:?}");
        let json = to_json(&edit).unwrap();
        assert_eq!(parse_import(&json).unwrap(), edit, "every kit token round-trips through JSON");

        let mut one = edit.clone();
        assert!(set_token(&mut one, "bg_accent", "#7d3cff").is_ok());
        assert_eq!(one.colors["bg_accent"], "#7d3cff");
        assert!(set_token(&mut one, "type_ui_size", "18").is_ok());
        assert_eq!(one.spacing["type_ui_size"], 18.0);
        assert!(set_token(&mut one, "type_ui_size", "999").is_err());
        assert!(parse_import(r#"{"spacing":{"type_ui_size":999.0}}"#).unwrap_err().contains("out of range"));
        assert!(parse_import(r#"{"colors":{"info_icon":"red"}}"#).unwrap_err().contains("invalid colour"));

        let mut big = ThemeEdit::default();
        for index in 0..=MAX_THEME_TOKENS {
            big.colors.insert(format!("text{index}"), "#ffffff".into());
        }
        assert!(validate(&big).unwrap_err().iter().any(|error| error.contains("too many theme tokens")));
    }

    #[test]
    fn invalid_tokens_in_a_stored_edit_are_skipped_not_applied() {
        let builtin = DocTheme::neutral(false);
        let original = builtin.fingerprint();
        let mut edit = ThemeEdit::default();
        edit.colors.insert("nope".into(), "#ffffff".into());
        edit.colors.insert("text".into(), "bogus".into());
        edit.spacing.insert("radius".into(), f32::NAN);
        let mut derived = builtin.clone();
        assert_eq!(apply(&mut derived, &edit), 0);
        assert_eq!(derived.fingerprint(), original);
    }
}
