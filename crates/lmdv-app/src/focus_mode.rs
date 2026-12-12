//! Pure geometry/state for the typewriter/focus reading mode (OI-215).
//!
//! The reader overlay that dims everything outside the focused band, and the
//! preference that turns the mode on, belong to the caller. This module only
//! computes a scroll offset, the two dim bands and the preference default. It
//! is data only: no Rune element, no layout, no I/O and no new strings.
//!
//! All vertical values are points in the article's scroll content with the
//! same origin: `caret_y` is the caret's distance from the top of the document
//! and `current_scroll` is the viewport's current top edge. Both regions are
//! half-open `[top, bottom)` bands in those same points.

/// A half-open vertical band `[top, bottom)` in scroll-content points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusRegion {
    pub top: f32,
    pub bottom: f32,
}

/// The comfort band the caret may occupy, as a fraction of the viewport.
const MIN_CENTRE_RATIO: f32 = 0.15;
const MAX_CENTRE_RATIO: f32 = 0.85;

/// The scroll offset that leaves `caret_y` at `centre_ratio` of the viewport.
///
/// `centre_ratio` is clamped to `0.15..=0.85` so the caret never lands against
/// an edge, and the result is clamped to non-negative because the document has
/// no scroll above its top. `current_scroll` is not folded into the target: the
/// caret's content position alone decides it, so an already-centred caret
/// returns the current offset and a caret move cannot accumulate drift. It is
/// used only as the no-op value for a degenerate (non-positive) viewport.
///
/// Any non-finite input yields `0.0`.
pub fn caret_scroll_target(current_scroll: f32, viewport_height: f32, caret_y: f32, centre_ratio: f32) -> f32 {
    if !current_scroll.is_finite() || !viewport_height.is_finite() || !caret_y.is_finite() || !centre_ratio.is_finite()
    {
        return 0.0;
    }
    // A zero/negative viewport has no centre to keep; leave the scroll alone
    // rather than jumping by the caret's whole content position.
    if viewport_height <= 0.0 {
        return current_scroll.max(0.0);
    }
    let ratio = centre_ratio.clamp(MIN_CENTRE_RATIO, MAX_CENTRE_RATIO);
    (caret_y - ratio * viewport_height).max(0.0)
}

/// The two bands outside `focus`, clipped to the viewport, top band first.
///
/// The result is `[0, focus.top)` followed by `[focus.bottom, viewport_height)`.
/// Focus bounds are clamped into the viewport and an inverted focus collapses
/// to zero height, so no band is ever emitted outside it. Bands with no height
/// are skipped: a focus filling the viewport produces an empty vector, a
/// zero-height focus produces the two bands on either side of that line.
///
/// A non-finite input or a non-positive viewport yields an empty vector.
pub fn dim_regions(viewport_height: f32, focus: FocusRegion) -> Vec<FocusRegion> {
    if !viewport_height.is_finite() || !focus.top.is_finite() || !focus.bottom.is_finite() {
        return Vec::new();
    }
    let height = viewport_height.max(0.0);
    if height == 0.0 {
        return Vec::new();
    }
    let top = focus.top.clamp(0.0, height);
    let bottom = focus.bottom.clamp(0.0, height).max(top);
    let mut out = Vec::with_capacity(2);
    if top > 0.0 {
        out.push(FocusRegion { top: 0.0, bottom: top });
    }
    if bottom < height {
        out.push(FocusRegion { top: bottom, bottom: height });
    }
    out
}

/// Whether focus mode is on. An unset preference means off.
pub fn is_enabled(pref: Option<bool>) -> bool {
    pref.unwrap_or(false)
}
