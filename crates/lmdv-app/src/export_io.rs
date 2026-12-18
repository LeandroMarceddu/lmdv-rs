//! Worker-only file access for the Share exports and the rich copy.
//!
//! Everything here runs inside a job spawned by [`crate::jobs::JobHub`], never
//! in a handler or a view (ADR-017). The UI hands in a snapshot [`ExportSpec`]
//! or [`crate::share::RichCopySpec`]; this module builds the export model once,
//! writes the chosen format atomically and, for Print…, opens the result. The
//! rich copy returns the clipboard HTML and the Markdown fallback without
//! touching the clipboard.
//!
//! Picture bytes are read only after [`lmdv_io::PathPolicy`] validated them
//! against the document folder; the destination's parent must exist and is
//! canonicalized. That is **one rule for HTML, DOCX and PDF**, including the
//! reference's PDF-only “create the parent folders” behavior: a save dialog
//! never produces a missing parent, and a headless export must not create
//! folders as a side effect. The stricter rule is deliberate (X-15).
//! Network and `data:` sources never reach the filesystem.
//!
//! Mermaid diagrams are laid out by the reader's own `rune-mermaid` engine and
//! serialized to static SVG (OI-106/OI-181). The style is the fixed light
//! article style, never the reader's palette or size (X-10), so the same
//! document exports byte-identically on any theme; DOCX rasterizes the SVG and
//! PDF embeds it directly.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lmdv_export::{
    AssetResolver, DocxOptions, ExportDoc, ExportedAsset, PdfOptions, RichOptions, export_rich_fragment,
    export_rich_html,
};
use lmdv_io::PathPolicy;
use lmdv_md::MdDoc;

use crate::share::{ExportFormat, ExportOutcome, ExportSpec, export_title_text, pdf_fonts};

/// Builds the export model once and writes the chosen format off the UI thread.
///
/// The model is the one the UI handed over when it is already at the snapshot's
/// revision; otherwise this worker parses the snapshot itself, so a job started
/// during the 120 ms preview debounce exports the edited text (OI-103).
pub(crate) fn run_export(spec: &ExportSpec) -> Result<ExportOutcome, String> {
    let assets = ExportAssets::for_source(spec.options.source_path.as_deref());
    let model = export_model("export", &spec.source, spec.revision, spec.model.as_ref())?;
    let mut options = spec.options.clone();
    options.title = Some(export_title_text(&model, &spec.title_base));
    let doc = ExportDoc::from_md(&model, &options, &assets).map_err(|error| error.to_string())?;
    let (bytes, font_note) = match spec.format {
        ExportFormat::Html => (doc.to_html().map_err(|error| error.to_string())?.into_bytes(), None),
        ExportFormat::Docx => (doc.to_docx(&DocxOptions::default()).map_err(|error| error.to_string())?, None),
        ExportFormat::Pdf => {
            let fonts = pdf_fonts();
            let options = PdfOptions {
                date: spec.pdf.as_ref().map(|pdf| pdf.date.clone()),
                break_on_h1: spec.pdf.as_ref().is_some_and(|pdf| pdf.break_on_h1),
                body_font: fonts.body_family.clone(),
                code_font: fonts.code_family.clone(),
                fonts: fonts.fonts.clone(),
                ..PdfOptions::default()
            };
            (doc.to_pdf(&options).map_err(|error| error.to_string())?, Some(fonts.note.clone()))
        }
    };
    let path = write_export(&spec.path, &bytes)?;
    if spec.open_viewer {
        // Print…: the viewer takes the temporary PDF now. If it cannot be
        // started, the file was never consumed and is removed at once;
        // otherwise the worker queues its removal after the viewer has had a
        // grace period (X-05, OI-104).
        if let Err(error) = open_external_path(&path) {
            if crate::share::is_print_temp(&path) {
                let _ = crate::share::remove_print_temp(&path);
            }
            return Err(format!("{}: {error}", path.display()));
        }
        if crate::share::is_print_temp(&path) {
            crate::share::schedule_print_temp_removal(path.clone());
        }
    }
    let warnings = doc.warnings.iter().map(|warning| warning.message.clone()).collect();
    Ok(ExportOutcome { path, bytes: bytes.len() as u64, format: spec.format, warnings, font_note })
}

/// Builds the rich clipboard fragment off the UI thread.
///
/// The plain form is the Markdown snapshot captured on the UI thread; the HTML
/// is the inline-styled export model, resolved through the same asset policy as
/// the file exports. A stale model is replaced by a parse of the snapshot, so
/// the copy and its plain form always describe one revision (OI-103). A
/// selection copy (R-26/X-03) builds one fragment over the selected top-level
/// blocks and keeps the selected text as its plain form.
pub(crate) fn run_rich_copy(spec: &crate::share::RichCopySpec) -> Result<crate::share::RichCopy, String> {
    let assets = ExportAssets::for_source(spec.options.source_path.as_deref());
    let model = export_model("copy", &spec.source, spec.revision, spec.model.as_ref())?;
    let mut options = spec.options.clone();
    options.title = Some(export_title_text(&model, &spec.title_base));
    let doc = ExportDoc::from_md(&model, &options, &assets).map_err(|error| error.to_string())?;
    let selection = spec.selection.as_ref();
    let options = RichOptions {
        lang: spec.options.lang.clone(),
        source_path: spec.options.source_path.clone(),
        // A whole-document copy names itself after the document; a selection
        // must not claim the document's label (`export_rich_fragment`).
        title: selection.is_none().then(|| doc.title.clone()),
    };
    match selection {
        Some(selection) => {
            let blocks = lmdv_export::blocks_for_source(&doc, selection.source.clone());
            let html = if blocks.is_empty() { String::new() } else { export_rich_fragment(&doc, blocks, &options) };
            Ok(crate::share::RichCopy { markdown: selection.plain.clone(), html })
        }
        None => {
            Ok(crate::share::RichCopy { markdown: spec.source.to_string(), html: export_rich_html(&doc, &options) })
        }
    }
}

/// Chooses the model a worker exports: an already current parse, else one made
/// from the snapshot at its revision.
fn export_model(what: &str, source: &str, revision: u64, model: Option<&Arc<MdDoc>>) -> Result<Arc<MdDoc>, String> {
    if let Some(model) = model.filter(|model| model.revision == revision) {
        return Ok(model.clone());
    }
    parse_snapshot(source, revision).map_err(|error| format!("the {what} could not parse the document: {error}"))
}

/// Parses `source` at `revision`, catching a parser panic like the parse job.
///
/// The parse workers and both Share workers use this one implementation, so a
/// malformed document never takes a worker (or the process) down (M-34).
pub(crate) fn parse_snapshot(source: &str, revision: u64) -> Result<Arc<MdDoc>, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lmdv_md::parse_with_revision(source, revision)))
        .map(Arc::new)
        .map_err(|panic| {
            let why = panic
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("no message");
            format!("the Markdown parser failed: {why}")
        })
}

/// Writes `bytes` to `path` atomically. The parent folder must exist; a target
/// inside it may not, and the folder is never created (X-15's one rule).
pub(crate) fn write_export(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    lmdv_io::path_policy::reject_network_or_device(path).map_err(|error| error.to_string())?;
    let target = lmdv_io::atomic::canonical_target(path)
        .map_err(|error| format!("{} cannot be used: {error}", path.display()))?;
    lmdv_io::atomic::write_atomic(&target, bytes).map_err(|error| format!("{}: {error}", target.display()))?;
    Ok(target)
}

/// Opens `path` with the desktop's handler. Called from a worker only, never
/// from a handler or a view.
pub(crate) fn open_external_path(path: &Path) -> Result<(), String> {
    lmdv_io::open_external(path).map_err(|error| error.to_string())
}

/// Reveals `path` in the desktop's file manager (selecting it where the file
/// manager supports it). Called from a worker only; a missing file reveals its
/// folder (X-05, OI-104).
pub(crate) fn reveal_path(path: &Path) -> Result<(), String> {
    lmdv_io::reveal_in_file_manager(path).map_err(|error| error.to_string())
}

/// The largest subtitle track exported: 2 MiB, matching the reader's track cap.
const MAX_SUBTITLE_BYTES: u64 = 2 * 1024 * 1024;

/// Resolves a local document-relative `<track>` source through the path policy
/// and returns its bytes with a static subtitle MIME type.
///
/// Only local relative paths under `root` are read: network, device, absolute,
/// escaping and `data:` sources answer `None`. WebVTT is detected by `.vtt`
/// extension or a `WEBVTT` header; SubRip requires `.srt`.
pub(crate) fn subtitle_asset(root: &Path, src: &str) -> Option<ExportedAsset> {
    let src = src.trim();
    if src.is_empty() || src.chars().any(char::is_control) {
        return None;
    }
    if src.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:")) {
        return None;
    }
    let path = crate::media::resolve_local_src(root, src)?;
    let mut policy = PathPolicy::new(root);
    policy.max_bytes = MAX_SUBTITLE_BYTES;
    let (resolved, bytes) = policy.read_asset(&path).ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_SUBTITLE_BYTES {
        return None;
    }
    let mime = subtitle_mime(&resolved.path, &bytes)?;
    Some(ExportedAsset::new(mime, bytes))
}

/// The static MIME type for a local subtitle file: `.vtt` or a `WEBVTT` header
/// is WebVTT, `.srt` is SubRip, anything else is refused.
fn subtitle_mime(path: &Path, bytes: &[u8]) -> Option<&'static str> {
    let extension = path.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("vtt") => Some("text/vtt"),
        Some("srt") => Some("application/x-subrip"),
        _ if has_webvtt_header(bytes) => Some("text/vtt"),
        _ => None,
    }
}

/// Whether `bytes` begin with a WebVTT header line (`WEBVTT` followed by a
/// space, tab, newline or end of file, optionally after a UTF-8 BOM).
fn has_webvtt_header(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    bytes.starts_with(b"WEBVTT") && bytes.get(6).is_none_or(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

/// Resolves a local picture through the document's path policy and returns its
/// bytes and MIME type. Network URLs, `data:` URIs and pictures outside the
/// document folder are refused; a Mermaid diagram is serialized to static SVG.
struct ExportAssets {
    root: Option<PathBuf>,
}

impl ExportAssets {
    /// Asserts pictures against `source_path`'s folder. A document with no file
    /// (pasted text) embeds no local pictures.
    fn for_source(source_path: Option<&Path>) -> Self {
        Self {
            root: source_path
                .and_then(Path::parent)
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(Path::to_path_buf),
        }
    }

    fn picture(&self, src: &str) -> Option<ExportedAsset> {
        let src = src.trim();
        if src.is_empty() || src.get(..5).is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:")) {
            return None;
        }
        let root = self.root.as_deref()?;
        let local = src.strip_prefix("file://").unwrap_or(src);
        let local = local.strip_prefix("localhost/").map(|rest| format!("/{rest}")).unwrap_or_else(|| local.to_owned());
        let policy = PathPolicy::new(root);
        let (resolved, bytes) = policy.read_asset(Path::new(&local)).ok()?;
        if bytes.is_empty() {
            return None;
        }
        Some(ExportedAsset::new(mime_for(&bytes, &resolved.path), bytes))
    }
}

impl AssetResolver for ExportAssets {
    fn image(&self, src: &str, _alt: &str) -> Option<ExportedAsset> {
        self.picture(src)
    }

    fn diagram(&self, source: &str) -> Option<ExportedAsset> {
        Some(ExportedAsset::new("image/svg+xml", diagram_svg(source)?))
    }

    fn subtitle(&self, src: &str) -> Option<ExportedAsset> {
        subtitle_asset(self.root.as_deref()?, src)
    }
}

/// One Mermaid source as a static SVG, with the fixed light export style.
///
/// The caller runs on the export worker; a source outside the supported subset
/// returns `None`, and the exporter keeps its code block with a
/// `DiagramFallback` warning (OI-106). The SVG names the generic sans family
/// and carries no script, image or remote reference (OI-181).
pub(crate) fn diagram_svg(source: &str) -> Option<Vec<u8>> {
    let style = rune_kit::mermaid::DiagramStyle::neutral(false);
    rune_kit::mermaid::render_svg(source, &style).map(String::into_bytes)
}

/// The image MIME type for an embedded picture: the extension first, then the
/// file's magic bytes for extensionless pictures.
fn mime_for(bytes: &[u8], path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        _ if bytes.starts_with(b"\x89PNG") => "image/png",
        _ if bytes.starts_with(b"\xff\xd8") => "image/jpeg",
        _ if bytes.starts_with(b"GIF8") => "image/gif",
        _ if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => "image/webp",
        _ if bytes.starts_with(b"BM") => "image/bmp",
        _ if is_avif(bytes) => "image/avif",
        _ if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") => "image/svg+xml",
        _ => "image/png",
    }
}

/// Whether `bytes` start with an AVIF (`ftyp` + `avif`/`avis` brand) header.
fn is_avif(bytes: &[u8]) -> bool {
    let brand = bytes.get(8..12);
    bytes.get(4..8) == Some(b"ftyp".as_slice())
        && (brand == Some(b"avif".as_slice()) || brand == Some(b"avis".as_slice()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extensionless_avif_is_recognized_by_its_header() {
        let mut avif = vec![0, 0, 0, 0x20];
        avif.extend_from_slice(b"ftypavif");
        assert!(is_avif(&avif));
        assert_eq!(mime_for(&avif, Path::new("picture")), "image/avif");
        assert_eq!(mime_for(&avif, Path::new("picture.avif")), "image/avif");
        assert!(!is_avif(b"\x89PNG\r\n\x1a\n"), "a PNG is not an AVIF");
    }

    #[test]
    fn export_assets_resolve_local_subtitle_tracks_and_refuse_others() {
        let dir = tempfile::tempdir().expect("temp folder");
        std::fs::write(dir.path().join("en.vtt"), "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHi\n").unwrap();
        std::fs::write(dir.path().join("fr.srt"), "1\n00:00:01,000 --> 00:00:02,000\nSalut\n").unwrap();
        std::fs::write(dir.path().join("captions"), "WEBVTT\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "not subtitles\n").unwrap();
        std::fs::write(dir.path().join("empty.vtt"), "").unwrap();
        let source = dir.path().join("notes.md");
        let assets = ExportAssets::for_source(Some(&source));

        let vtt = assets.subtitle("en.vtt").expect("a local WebVTT track");
        assert_eq!(vtt.mime, "text/vtt");
        assert!(vtt.bytes.starts_with(b"WEBVTT"));
        let srt = assets.subtitle("./fr.srt").expect("a local SRT track");
        assert_eq!(srt.mime, "application/x-subrip");
        let header = assets.subtitle("captions").expect("a header-detected WebVTT track");
        assert_eq!(header.mime, "text/vtt");

        assert_eq!(assets.subtitle("notes.txt"), None);
        assert_eq!(assets.subtitle("empty.vtt"), None);
        assert_eq!(assets.subtitle("missing.vtt"), None);
        for refused in [
            "",
            "data:text/vtt;base64,V0VCVlRU",
            "https://example.test/en.vtt",
            "file:///etc/passwd",
            "/etc/passwd",
            "../outside.vtt",
            "%2e%2e/outside.vtt",
            "//server/share/en.vtt",
            r"\\server\share\en.vtt",
            r"C:\media\en.vtt",
        ] {
            assert_eq!(assets.subtitle(refused), None, "{refused} must be refused");
        }
        let no_source = ExportAssets::for_source(None);
        assert_eq!(no_source.subtitle("en.vtt"), None, "pasted text has no document folder");
    }
}
