//! A window's toolbar: leading, centre and trailing slots in a band the window drags by.

use rune::{El, SystemMaterial, row, text};

use crate::Kit;

/// The toolbar band's height, macOS 26's unified toolbar. The traffic lights centre in it when
/// the window places them at y = (48 - 14) / 2 = 17.
pub const TOOLBAR_HEIGHT: f32 = 48.0;

const CONTROL: f32 = 28.0;

/// The toolbar band's height under `k`: [`TOOLBAR_HEIGHT`] at the theme's text size, growing
/// by as much as a regular control grows with [`Kit::text_scale`].
pub fn toolbar_height(k: &Kit) -> f32 {
    TOOLBAR_HEIGHT + k.text_size(CONTROL) - CONTROL
}
/// Padding at the band's ends.
const PAD: f32 = 12.0;

/// A toolbar: `Toolbar::new().leading(..).title("..").trailing(..).build(&kit)`. The band is a
/// window drag region (buttons in it keep their presses) and its centre slot flexes between the
/// sides: it takes what they leave and truncates rather than pushing a control off the band.
pub struct Toolbar {
    leading: Vec<El>,
    center: Option<El>,
    title: Option<String>,
    label: Option<String>,
    trailing: Vec<El>,
    pad: Option<f32>,
    material: Option<SystemMaterial>,
}

impl Toolbar {
    pub fn new() -> Toolbar {
        Toolbar {
            leading: Vec::new(),
            center: None,
            title: None,
            label: None,
            trailing: Vec::new(),
            pad: None,
            material: None,
        }
    }
    pub fn leading(mut self, e: El) -> Self {
        self.leading.push(e);
        self
    }
    pub fn trailing(mut self, e: El) -> Self {
        self.trailing.push(e);
        self
    }
    /// The centre slot. Replaces a [`Toolbar::title`].
    pub fn center(mut self, e: El) -> Self {
        self.center = Some(e);
        self.title = None;
        self
    }
    /// A centred title in the kit's medium UI type.
    pub fn title(mut self, t: impl Into<String>) -> Self {
        self.title = Some(t.into());
        self.center = None;
        self
    }
    /// The band's accessible name, when its centre is a custom element rather than [`Self::title`].
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
    /// Backs the band with a system material (macOS blurs what's behind a transparent
    /// window). Elsewhere, and headless, the kit's base background draws instead.
    pub fn material(mut self, m: SystemMaterial) -> Self {
        self.material = Some(m);
        self
    }

    /// The leading padding a `SplitView` works out (traffic lights and its sidebar toggle).
    pub(super) fn padding(mut self, points: f32) -> Self {
        self.pad = Some(points);
        self
    }

    pub fn build(self, k: &Kit) -> El {
        let c = &k.c;
        let pl = self.pad.unwrap_or(PAD);
        let mut band =
            row().key("toolbar").role("toolbar").w_full().h(toolbar_height(k)).pl(pl).pr(PAD).gap(8.0).center_y().window_drag();
        if let Some(t) = self.title.as_ref().or(self.label.as_ref()) {
            band = band.label(t.clone());
        }
        // Leading first: the app's order is kept and it gives way before the centre.
        band = band.child(row().key("leading").gap(4.0).center_y().shrink().min_w(0.0).children(self.leading));
        let center = match (self.center, self.title) {
            (Some(e), _) => Some(e),
            (None, Some(t)) => Some(text(t).key("title").font(k.ty.ui_medium).color(c.text_base).truncate()),
            _ => None,
        };
        if let Some(center) = center {
            // A flex child between the sides, not an overlay pinned across the band. It takes
            // only the room the leading and trailing controls leave, and shrinks to nothing
            // under pressure, so a long title truncates instead of pushing a control off the
            // band. `center` keeps the words in the middle of what's left.
            band = band.child(row().key("center").grow(1.0).shrink().min_w(0.0).center().child(center.shrink().min_w(0.0)));
        }
        band = band
            // The trailing slot shrinks too, so every control stays inside the band.
            .child(row().key("trailing").gap(4.0).center_y().shrink().min_w(0.0).children(self.trailing));
        if let Some(m) = self.material {
            band = band.system_material(m).fill(c.bg_base);
        }
        band
    }
}

impl Default for Toolbar {
    fn default() -> Self {
        Self::new()
    }
}
