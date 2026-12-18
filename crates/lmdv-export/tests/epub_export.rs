//! End-to-end checks for the EPUB 3 container and its navigation document.
//!
//! The archive parts are read back with `zip` and every XML part is parsed with
//! `roxmltree`, the same pure-Rust check the DOCX tests use in place of
//! `xmllint` (no external binary, no network).

use std::io::{Cursor, Read};

use lmdv_export::{AssetResolver, EPUB_MIME, ExportOptions, ExportedAsset, NoAssets, export_epub};
use zip::CompressionMethod;
use zip::ZipArchive;

const NAV: &str = "OEBPS/nav.xhtml";
const CONTENT: &str = "OEBPS/content.xhtml";

const RICH: &str =
    concat!("# One\n\n", "## Two\n\n", "#### Four\n\n", "### Three\n\n", "## Two B\n\n", "# Uno\n\n", "###### Six\n",);

fn epub(markdown: &str) -> Vec<u8> {
    let doc = lmdv_md::parse(markdown);
    export_epub(&doc, &ExportOptions::default(), &NoAssets).expect("a packaged EPUB")
}

fn archive(bytes: &[u8]) -> ZipArchive<Cursor<&[u8]>> {
    ZipArchive::new(Cursor::new(bytes)).expect("a readable EPUB")
}

fn text(bytes: &[u8], name: &str) -> String {
    let mut zip = archive(bytes);
    let mut entry = zip.by_name(name).unwrap_or_else(|_| panic!("{name} is in the EPUB"));
    let mut out = String::new();
    entry.read_to_string(&mut out).unwrap();
    out
}

fn bytes_of(bytes: &[u8], name: &str) -> Vec<u8> {
    let mut zip = archive(bytes);
    let mut entry = zip.by_name(name).unwrap_or_else(|_| panic!("{name} is in the EPUB"));
    let mut out = Vec::new();
    entry.read_to_end(&mut out).unwrap();
    out
}

fn xml(source: &str) -> roxmltree::Document<'_> {
    roxmltree::Document::parse(source).unwrap_or_else(|error| panic!("well-formed XML: {error}\n{source}"))
}

fn is_heading(node: roxmltree::Node<'_, '_>) -> bool {
    matches!(node.tag_name().name(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn node_text(node: roxmltree::Node<'_, '_>) -> String {
    node.descendants().filter(|child| child.is_text()).filter_map(|child| child.text()).collect()
}

/// Every heading in content.xhtml, in document order, with its id and text.
fn content_headings(source: &str) -> Vec<(String, String)> {
    xml(source)
        .descendants()
        .filter(|node| is_heading(*node))
        .map(|node| (node.attribute("id").unwrap_or("").to_owned(), node_text(node)))
        .collect()
}

/// Every navigation link, in document order, with its href, label and the
/// number of `<ol>` ancestors (1 = top level).
fn nav_links(source: &str) -> Vec<(String, String, usize)> {
    xml(source)
        .descendants()
        .filter(|node| node.has_tag_name("a"))
        .map(|node| {
            let href = node.attribute("href").unwrap_or("").to_owned();
            let depth = node.ancestors().filter(|ancestor| ancestor.has_tag_name("ol")).count();
            (href, node_text(node), depth)
        })
        .collect()
}

#[test]
fn figure_and_figcaption_are_well_formed_xhtml() {
    let bytes = epub("<figure><figcaption>Cap <strong>one</strong></figcaption></figure>\n");
    let content = text(&bytes, CONTENT);
    let document = xml(&content);
    let figure = document.descendants().find(|node| node.has_tag_name("figure")).expect("a figure");
    let caption = document.descendants().find(|node| node.has_tag_name("figcaption")).expect("a figcaption");
    assert_eq!(node_text(figure), "Cap one");
    assert_eq!(node_text(caption), "Cap one");
}

#[test]
fn the_container_and_every_xml_part_are_well_formed() {
    let bytes = epub(RICH);
    let mut zip = archive(&bytes);
    assert!(zip.len() >= 5);
    let mut first = zip.by_index(0).unwrap();
    assert_eq!(first.name(), "mimetype");
    assert_eq!(first.compression(), CompressionMethod::Stored);
    let mut mime = String::new();
    first.read_to_string(&mut mime).unwrap();
    assert_eq!(mime, EPUB_MIME);

    for name in ["META-INF/container.xml", "OEBPS/content.opf", NAV, CONTENT] {
        let source = text(&bytes, name);
        let document = xml(&source);
        assert!(document.root_element().has_children(), "{name} has content");
    }
    let opf = text(&bytes, "OEBPS/content.opf");
    assert!(opf.contains("version=\"3.0\""), "an EPUB 3 package");
    assert!(opf.contains("properties=\"nav\""), "the nav is declared");
    assert!(opf.contains("<spine>") && opf.contains("itemref"), "a spine exists");
}

#[test]
fn nav_fragments_match_the_content_heading_ids_in_order() {
    let bytes = epub(RICH);
    let headings = content_headings(&text(&bytes, CONTENT));
    let links = nav_links(&text(&bytes, NAV));

    assert_eq!(headings.len(), 7, "one entry per heading, all levels: {headings:?}");
    assert_eq!(links.len(), headings.len(), "no whole-document shortcut remains");
    for ((id, label), (href, nav_label, _)) in headings.iter().zip(&links) {
        assert_eq!(href, &format!("content.xhtml#{id}"), "the fragment is the content heading id");
        assert_eq!(nav_label, label, "the entry is labelled by its heading");
    }
    assert!(
        links.iter().all(|(href, _, _)| href.starts_with("content.xhtml#")),
        "the nav never points outside the package: {links:?}"
    );
}

#[test]
fn nav_nesting_follows_the_heading_levels() {
    let bytes = epub(RICH);
    let links = nav_links(&text(&bytes, NAV));
    let depths: Vec<usize> = links.into_iter().map(|(_, _, depth)| depth).collect();
    // Levels are 1, 2, 4, 3, 2, 1, 6: the h4 nests once under h2, the later h3
    // becomes its sibling, and h6 after h1 nests once (not five times).
    assert_eq!(depths, vec![1, 2, 3, 3, 2, 1, 2]);
}

#[test]
fn duplicate_and_escaped_headings_stay_aligned_and_well_formed() {
    let markdown = "# Fish & Chips <3\n\n# Fish & Chips <3\n\n## Quote \" and ' apostrophe\n";
    let bytes = epub(markdown);
    let headings = content_headings(&text(&bytes, CONTENT));
    let links = nav_links(&text(&bytes, NAV));
    assert_eq!(headings.len(), 3);
    assert_eq!(links.len(), 3);
    assert_ne!(headings[0].0, headings[1].0, "duplicate headings get distinct stable ids");
    for ((id, label), (href, nav_label, _)) in headings.iter().zip(&links) {
        assert_eq!(href, &format!("content.xhtml#{id}"));
        assert_eq!(nav_label, label);
    }
    assert_eq!(links[0].1, "Fish & Chips <3");
    assert!(links[2].1.contains("apostrophe"), "the label comes from the heading text: {:?}", links[2].1);
}

#[test]
fn subtitle_tracks_are_extracted_as_manifest_media_files() {
    struct TrackAssets;
    impl AssetResolver for TrackAssets {
        fn image(&self, src: &str, _alt: &str) -> Option<ExportedAsset> {
            (src.ends_with("pic.png")).then(|| ExportedAsset::new("image/png", b"\x89PNG\r\n\x1a\nlmdv".to_vec()))
        }

        fn diagram(&self, _source: &str) -> Option<ExportedAsset> {
            None
        }

        fn subtitle(&self, src: &str) -> Option<ExportedAsset> {
            if src.ends_with("en.vtt") {
                Some(ExportedAsset::new("text/vtt", b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHello\n".to_vec()))
            } else if src.ends_with("fr.srt") {
                Some(ExportedAsset::new("application/x-subrip", b"1\n00:00:01,000 --> 00:00:02,000\nSalut\n".to_vec()))
            } else {
                None
            }
        }
    }

    let markdown = concat!(
        "# Media\n\n",
        "![a picture](pic.png)\n\n",
        "<div><video src=\"./clip.mp4\" controls>",
        "<track kind=\"subtitles\" src=\"./en.vtt\" srclang=\"en\" label=\"English\" default>",
        "<track kind=\"captions\" src=\"./fr.srt\" srclang=\"fr\" label=\"Francais\">",
        "</video></div>\n",
    );
    let doc = lmdv_md::parse(markdown);
    let opts = ExportOptions { source_path: Some("/home/jane/docs/notes.md".into()), ..ExportOptions::default() };
    let first = export_epub(&doc, &opts, &TrackAssets).expect("a packaged EPUB");
    let second = export_epub(&doc, &opts, &TrackAssets).expect("a packaged EPUB");
    assert_eq!(first, second, "track packaging stays deterministic");

    let vtt = b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHello\n";
    let srt = b"1\n00:00:01,000 --> 00:00:02,000\nSalut\n";
    assert_eq!(bytes_of(&first, "OEBPS/media/track-0001.vtt"), vtt);
    assert_eq!(bytes_of(&first, "OEBPS/media/track-0002.srt"), srt);
    assert_eq!(bytes_of(&first, "OEBPS/images/img-0001.png"), b"\x89PNG\r\n\x1a\nlmdv");

    let opf = text(&first, "OEBPS/content.opf");
    assert!(opf.contains("<item id=\"img1\" href=\"images/img-0001.png\" media-type=\"image/png\" />"), "{opf}");
    assert!(opf.contains("<item id=\"track1\" href=\"media/track-0001.vtt\" media-type=\"text/vtt\" />"), "{opf}");
    assert!(
        opf.contains("<item id=\"track2\" href=\"media/track-0002.srt\" media-type=\"application/x-subrip\" />"),
        "{opf}"
    );

    let content = text(&first, CONTENT);
    assert!(!content.contains("src=\"data:"), "no data URI is left in the content:\n{content}");
    assert!(content.contains("images/img-0001.png"));
    assert!(content.contains("media/track-0001.vtt") && content.contains("media/track-0002.srt"));
    let document = xml(&content);
    let tracks: Vec<roxmltree::Node<'_, '_>> =
        document.descendants().filter(|node| node.has_tag_name("track")).collect();
    assert_eq!(tracks.len(), 2, "both tracks are inside the video element:\n{content}");
    assert_eq!(tracks[0].attribute("kind"), Some("subtitles"));
    assert_eq!(tracks[0].attribute("src"), Some("media/track-0001.vtt"));
    assert_eq!(tracks[0].attribute("srclang"), Some("en"));
    assert_eq!(tracks[0].attribute("label"), Some("English"));
    assert_eq!(tracks[0].attribute("default"), Some("default"));
    assert_eq!(tracks[1].attribute("kind"), Some("captions"));
    assert_eq!(tracks[1].attribute("src"), Some("media/track-0002.srt"));
    assert!(tracks[1].attribute("default").is_none());
}

#[test]
fn the_package_is_deterministic() {
    let doc = lmdv_md::parse(RICH);
    let first = export_epub(&doc, &ExportOptions::default(), &NoAssets).unwrap();
    let second = export_epub(&doc, &ExportOptions::default(), &NoAssets).unwrap();
    assert_eq!(first, second, "no clock or random id enters the archive");
}
