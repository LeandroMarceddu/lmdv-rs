//! Pure planning for pasted/dropped assets (OI-216).
//!
//! The planner never touches the filesystem: it picks a deterministic,
//! sanitized `assets/<slug>.<ext>` destination beside the document and builds
//! the percent-encoded Markdown image link the editor inserts. The exclusive,
//! policy-checked write is `lmdv_io::assets::store_bytes` on a worker, so this
//! module has no `std::fs` and can run in a handler or view.

use std::path::{Path, PathBuf};

use lmdv_io::assets::{ASSETS_DIR, asset_file_name, markdown_destination};

/// What the editor needs to insert a pasted or dropped asset (OI-216).
#[derive(Clone, Debug, PartialEq)]
pub struct AssetPlan {
    /// The Markdown image link to insert at the caret, for example
    /// `![](assets/my%20picture.png)`.
    pub relative_link: String,
    /// The `assets/<slug>.<ext>` destination: absolute when `document` is
    /// absolute, document-relative otherwise.
    pub target: PathBuf,
}

/// Plans the destination and Markdown link for an asset named `name` (OI-216).
///
/// The base name is sanitized by `lmdv_io::assets::asset_slug` (Unicode word
/// characters, `-` and `_`, lowercased; separators and other punctuation
/// dropped; empty becomes `pasted`) and the extension by
/// `lmdv_io::assets::asset_extension` (lowercase ASCII alphanumerics). The
/// result is a single flat file under `assets/`, so it cannot escape the
/// document folder. The link's destination keeps `/` separators and
/// percent-encodes every other non-unreserved byte.
pub fn plan(document: &Path, name: &str, extension: &str) -> AssetPlan {
    let file_name = asset_file_name(name, extension);
    let relative = PathBuf::from(ASSETS_DIR).join(&file_name);
    let target = match document.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        Some(folder) => folder.join(&relative),
        None => relative,
    };
    let destination = format!("{ASSETS_DIR}/{file_name}");
    AssetPlan { relative_link: format!("![]({})", markdown_destination(&destination)), target }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_sanitizes_the_name_and_builds_the_markdown_link() {
        let planned = plan(Path::new("/docs/note.md"), "My Picture", "PNG");
        assert_eq!(planned.target, PathBuf::from("/docs/assets/mypicture.png"));
        assert_eq!(planned.relative_link, "![](assets/mypicture.png)");
    }

    #[test]
    fn plan_falls_back_to_pasted_and_percent_encodes_the_destination() {
        let planned = plan(Path::new("note.md"), "../", "png");
        assert_eq!(planned.target, PathBuf::from("assets/pasted.png"), "a bare document stays relative");
        assert_eq!(planned.relative_link, "![](assets/pasted.png)");

        let planned = plan(Path::new("/docs/note.md"), "Café", "png");
        assert_eq!(planned.target, PathBuf::from("/docs/assets/café.png"));
        assert_eq!(planned.relative_link, "![](assets/caf%C3%A9.png)");
    }

    #[test]
    fn plan_keeps_path_separators_out_of_the_target() {
        let planned = plan(Path::new("/docs/note.md"), "../../etc/passwd", "png");
        assert_eq!(planned.target, PathBuf::from("/docs/assets/etcpasswd.png"));
        assert!(planned.target.starts_with("/docs/assets"));
        assert_eq!(planned.relative_link, "![](assets/etcpasswd.png)");
    }

    #[test]
    fn plan_accepts_separate_stem_and_extension_spellings() {
        let planned = plan(Path::new("/docs/note.md"), "photo.png", "png");
        assert_eq!(planned.target, PathBuf::from("/docs/assets/photopng.png"));
        assert_eq!(planned.relative_link, "![](assets/photopng.png)");
    }
}
