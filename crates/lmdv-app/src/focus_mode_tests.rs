//! Unit tests for the pure focus-mode geometry/state (OI-215).

use crate::focus_mode::{FocusRegion, caret_scroll_target, dim_regions, is_enabled};

fn region(top: f32, bottom: f32) -> FocusRegion {
    FocusRegion { top, bottom }
}

/// Scroll offsets are computed in floating point; clamp edges are integers,
/// so a small tolerance keeps the tests about behavior, not rounding.
fn assert_close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-3, "expected {expected}, got {actual}");
}

#[test]
fn a_caret_centres_at_half_the_viewport() {
    // A caret 700 points into the document, in a 1000-tall viewport: 700 - 500.
    assert_close(caret_scroll_target(0.0, 1000.0, 700.0, 0.5), 200.0);
    // An already-centred caret keeps its current offset.
    assert_close(caret_scroll_target(200.0, 1000.0, 700.0, 0.5), 200.0);
    // current_scroll never biases the target: the content position alone decides.
    assert_close(caret_scroll_target(900.0, 1000.0, 700.0, 0.5), 200.0);
    assert_close(caret_scroll_target(0.0, 800.0, 400.0, 0.5), 0.0);
    assert_close(caret_scroll_target(300.0, 800.0, 700.0, 0.5), 300.0);
}

#[test]
fn off_centre_ratios_are_clamped_to_the_comfort_band() {
    // 0.0 and below become 0.15: 700 - 0.15 * 1000.
    assert_close(caret_scroll_target(0.0, 1000.0, 700.0, 0.0), 550.0);
    assert_close(caret_scroll_target(0.0, 1000.0, 700.0, -2.0), 550.0);
    // 1.0 and above become 0.85: 700 - 850 is negative, so the offset is 0.
    assert_close(caret_scroll_target(0.0, 1000.0, 700.0, 1.0), 0.0);
    assert_close(caret_scroll_target(0.0, 1000.0, 700.0, 2.0), 0.0);
    // Ratios inside the band are used verbatim; a positive target still
    // clamps to zero when the caret is above the viewport centre.
    assert_close(caret_scroll_target(0.0, 1000.0, 700.0, 0.25), 450.0);
    assert_close(caret_scroll_target(0.0, 1000.0, 700.0, 0.75), 0.0);
}

#[test]
fn a_caret_above_the_top_or_a_negative_target_never_scrolls_past_zero() {
    // A caret above the document top, or too near the viewport top, clamps to 0.
    assert_close(caret_scroll_target(0.0, 1000.0, -50.0, 0.5), 0.0);
    assert_close(caret_scroll_target(0.0, 1000.0, 200.0, 0.5), 0.0);
    assert_close(caret_scroll_target(500.0, 1000.0, -50.0, 0.15), 0.0);
}

#[test]
fn a_degenerate_viewport_is_a_no_op_and_non_finite_inputs_are_safe() {
    // Zero/negative viewport height has no centre: keep the current offset.
    assert_close(caret_scroll_target(120.0, 0.0, 700.0, 0.5), 120.0);
    assert_close(caret_scroll_target(120.0, -10.0, 700.0, 0.5), 120.0);
    // A stale negative offset still clamps to non-negative on that path.
    assert_close(caret_scroll_target(-40.0, 0.0, 700.0, 0.5), 0.0);
    // Any non-finite input is a safe zero, whatever the other values are.
    for current in [0.0, 120.0, -5.0] {
        assert_close(caret_scroll_target(f32::NAN, 1000.0, 700.0, 0.5), 0.0);
        assert_close(caret_scroll_target(current, f32::NAN, 700.0, 0.5), 0.0);
        assert_close(caret_scroll_target(current, f32::INFINITY, 700.0, 0.5), 0.0);
        assert_close(caret_scroll_target(current, 1000.0, f32::NEG_INFINITY, 0.5), 0.0);
        assert_close(caret_scroll_target(current, 1000.0, 700.0, f32::NAN), 0.0);
    }
}

#[test]
fn dim_regions_are_the_bands_above_and_below_the_focus() {
    assert_eq!(dim_regions(600.0, region(200.0, 400.0)), vec![region(0.0, 200.0), region(400.0, 600.0)]);
}

#[test]
fn dim_regions_skip_zero_height_bands() {
    // A focus touching an edge leaves only the opposite band.
    assert_eq!(dim_regions(600.0, region(0.0, 400.0)), vec![region(400.0, 600.0)]);
    assert_eq!(dim_regions(600.0, region(200.0, 600.0)), vec![region(0.0, 200.0)]);
    // A focus filling the viewport dims nothing.
    assert!(dim_regions(600.0, region(0.0, 600.0)).is_empty());
    // A zero-height focus is a line, not a band: both sides are dimmed.
    assert_eq!(dim_regions(600.0, region(250.0, 250.0)), vec![region(0.0, 250.0), region(250.0, 600.0)]);
}

#[test]
fn dim_regions_clip_focus_to_the_viewport() {
    // Out-of-range focus never emits a band outside [0, height].
    assert!(dim_regions(600.0, region(-20.0, 700.0)).is_empty());
    assert_eq!(dim_regions(600.0, region(700.0, 800.0)), vec![region(0.0, 600.0)]);
    assert_eq!(dim_regions(600.0, region(-100.0, -50.0)), vec![region(0.0, 600.0)]);
    // An inverted focus collapses to zero height, so every band is dimmed.
    assert_eq!(dim_regions(600.0, region(400.0, 200.0)), vec![region(0.0, 400.0), region(400.0, 600.0)]);
}

#[test]
fn dim_regions_are_empty_for_degenerate_or_non_finite_inputs() {
    assert!(dim_regions(0.0, region(0.0, 0.0)).is_empty());
    assert!(dim_regions(-10.0, region(-10.0, 10.0)).is_empty());
    assert!(dim_regions(f32::NAN, region(0.0, 10.0)).is_empty());
    assert!(dim_regions(f32::INFINITY, region(0.0, 10.0)).is_empty());
    assert!(dim_regions(600.0, region(f32::NAN, 400.0)).is_empty());
    assert!(dim_regions(600.0, region(200.0, f32::NEG_INFINITY)).is_empty());
}

#[test]
fn focus_mode_is_off_unless_explicitly_enabled() {
    assert!(!is_enabled(None));
    assert!(!is_enabled(Some(false)));
    assert!(is_enabled(Some(true)));
}
