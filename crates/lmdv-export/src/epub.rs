//! Offline EPUB 3 packaging over the self-contained HTML export (OI-228).
//!
//! The HTML writer already resolves pictures, formulas and diagrams into one
//! standalone document with `data:` images. This module turns that document into
//! a valid EPUB 3 container: the `mimetype` entry is first and stored, a
//! `META-INF/container.xml` points at the OPF, and the OPF declares the nav and
//! content XHTML documents plus one manifest item per extracted image. Data URI
//! images are written as real files beside the content so a reading app never
//! has to support `data:` URLs.
//!
//! No file I/O and no network happen here — the bytes are returned to the app,
//! which writes them through the same atomic, path-checked export job the other
//! formats use. Entry order and timestamps are fixed, so two exports of the same
//! document are byte-identical.

use std::fmt::Write as _;
use std::io::{Cursor, Write};

use zip::write::{FileOptions, SimpleFileOptions};
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::{ExportDoc, ExportOptions};

/// The one media type an EPUB container declares.
pub const EPUB_MIME: &str = "application/epub+zip";

/// `String` keeps this module's errors out of the shared [`crate::ExportError`]
/// enum: packaging only fails on a ZIP writer error or an HTML render error.
type EpubResult = Result<Vec<u8>, String>;

/// Fixed ZIP timestamp (the EPUB-safe 1980-01-01), for deterministic output.
fn zip_time() -> DateTime {
    DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).unwrap_or_default()
}

fn file_options(method: CompressionMethod) -> SimpleFileOptions {
    FileOptions::default().compression_method(method).last_modified_time(zip_time())
}

/// Packages a parsed document as an EPUB 3 container.
///
/// This is [`crate::export_html`] followed by [`export_epub_doc`]; use the two
/// steps when an EPUB and another format share one resolved model.
pub fn export_epub(doc: &lmdv_md::MdDoc, opts: &ExportOptions, assets: &dyn crate::AssetResolver) -> EpubResult {
    let model = ExportDoc::from_md(doc, opts, assets).map_err(|error| error.to_string())?;
    export_epub_doc(&model)
}

/// Packages an already-resolved [`ExportDoc`] into an EPUB 3 container.
pub fn export_epub_doc(doc: &ExportDoc) -> EpubResult {
    let html = doc.to_html().map_err(|error| error.to_string())?;
    let lang = if doc.lang.trim().is_empty() { "en" } else { doc.lang.as_str() };
    build(&html, &doc.title, lang)
}

/// Packages one self-contained HTML string, with `title` and `lang` in the OPF
/// metadata. Kept public so a caller that already has the HTML need not rebuild
/// the export model.
pub fn epub_from_html(html: &str, title: &str, lang: &str) -> EpubResult {
    build(html, title, if lang.trim().is_empty() { "en" } else { lang })
}

fn build(html: &str, title: &str, lang: &str) -> EpubResult {
    let (with_files, images) = extract_data_images(html);
    let xhtml = as_xhtml(&with_files);
    let container = container_xml();
    let opf = package_opf(title, lang, &images);
    let nav = nav_xhtml(title, lang);

    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    // EPUB requires this entry first, stored and without compression.
    writer.start_file("mimetype", file_options(CompressionMethod::Stored)).map_err(zip_failure)?;
    writer.write_all(EPUB_MIME.as_bytes()).map_err(|error| error.to_string())?;
    for (name, text) in [
        ("META-INF/container.xml", container.as_str()),
        ("OEBPS/content.opf", opf.as_str()),
        ("OEBPS/nav.xhtml", nav.as_str()),
        ("OEBPS/content.xhtml", xhtml.as_str()),
    ] {
        writer.start_file(name, file_options(CompressionMethod::Deflated)).map_err(zip_failure)?;
        writer.write_all(text.as_bytes()).map_err(|error| error.to_string())?;
    }
    for (index, image) in images.iter().enumerate() {
        let name = format!("OEBPS/images/img-{:04}.{}", index + 1, image.extension);
        writer.start_file(name, file_options(CompressionMethod::Stored)).map_err(zip_failure)?;
        writer.write_all(&image.bytes).map_err(|error| error.to_string())?;
    }
    let cursor = writer.finish().map_err(zip_failure)?;
    Ok(cursor.into_inner())
}

fn zip_failure(error: zip::result::ZipError) -> String {
    error.to_string()
}

/// One extracted `data:` image, with its manifest media type and extension.
struct ImageFile {
    mime: &'static str,
    extension: &'static str,
    bytes: Vec<u8>,
}

/// Rewrites `data:` image sources to relative files and returns their bytes.
///
/// A source that is not a base64 data image is left untouched, so the output
/// stays self-contained even for an unrecognised URI.
fn extract_data_images(html: &str) -> (String, Vec<ImageFile>) {
    let mut out = String::with_capacity(html.len());
    let mut images = Vec::new();
    let mut rest = html;
    while let Some(position) = rest.find("src=\"data:") {
        // `src="` is five bytes; keep the attribute's opening in the output.
        out.push_str(&rest[..position + 5]);
        let after = &rest[position + 5..];
        let Some(end) = after.find('"') else {
            out.push_str(rest);
            return (out, images);
        };
        let uri = &after[..end];
        match decode_data_image(uri) {
            Some((mime, extension, bytes)) => {
                let name = format!("images/img-{:04}.{}", images.len() + 1, extension);
                out.push_str(&name);
                images.push(ImageFile { mime, extension, bytes });
            }
            None => out.push_str(uri),
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    (out, images)
}

fn decode_data_image(uri: &str) -> Option<(&'static str, &'static str, Vec<u8>)> {
    let payload = uri.strip_prefix("data:")?;
    let (meta, encoded) = payload.split_once(',')?;
    let mime = meta.strip_suffix(";base64")?;
    let (mime, extension) = match mime {
        "image/png" => ("image/png", "png"),
        "image/jpeg" => ("image/jpeg", "jpg"),
        "image/gif" => ("image/gif", "gif"),
        "image/webp" => ("image/webp", "webp"),
        "image/avif" => ("image/avif", "avif"),
        "image/bmp" => ("image/bmp", "bmp"),
        "image/svg+xml" => ("image/svg+xml", "svg"),
        _ => return None,
    };
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    (!bytes.is_empty()).then_some((mime, extension, bytes))
}

/// Turns the HTML writer's output into well-formed XHTML.
///
/// The generated markup already XML-escapes text and attributes. What remains
/// is the HTML5 doctype, the missing XHTML namespace, the style element's raw
/// CSS and the HTML void tags, all handled by a small scanner so no external
/// HTML/XML dependency is needed.
fn as_xhtml(html: &str) -> String {
    let source = html.strip_prefix("<!doctype html>\n").unwrap_or(html);
    let source = source.replacen("<html lang=", "<html xmlns=\"http://www.w3.org/1999/xhtml\" lang=", 1);
    let source = source.replacen("<style>\n", "<style>\n<![CDATA[\n", 1).replacen("</style>", "\n]]>\n</style>", 1);
    let mut out = String::with_capacity(source.len() + 64);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&close_void_tags(&source));
    out
}

const VOID_TAGS: [&str; 6] = ["meta", "hr", "br", "img", "input", "link"];

/// Gives HTML's valueless boolean attributes an XML value.
///
/// The HTML writer emits `<input … disabled>` and `<input … checked>`; XML (and
/// so XHTML) requires `disabled="disabled"`. Attribute values are left alone.
fn normalize_boolean_attributes(tag: &str) -> String {
    let mut out = String::with_capacity(tag.len() + 24);
    let bytes = tag.as_bytes();
    let mut index = 0;
    let mut quote = 0u8;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            let ch = tag[index..].chars().next().expect("a byte boundary");
            out.push(ch);
            index += ch.len_utf8();
            if byte == quote {
                quote = 0;
            }
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = byte;
            let ch = tag[index..].chars().next().expect("a byte boundary");
            out.push(ch);
            index += ch.len_utf8();
            continue;
        }
        let boundary = index == 0 || bytes[index - 1].is_ascii_whitespace();
        let attribute = ["disabled", "checked"].into_iter().find(|name| {
            tag[index..].starts_with(name)
                && bytes
                    .get(index + name.len())
                    .is_none_or(|next| next.is_ascii_whitespace() || *next == b'>' || *next == b'/')
        });
        if boundary && let Some(name) = attribute {
            out.push_str(name);
            out.push_str("=\"");
            out.push_str(name);
            out.push('"');
            index += name.len();
            continue;
        }
        let ch = tag[index..].chars().next().expect("a byte boundary");
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// Adds a `/` before the `>` of each HTML void tag, honouring quoted values.
fn close_void_tags(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len() + 32);
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'<' && bytes.get(index + 1) != Some(&b'/') {
            let name_start = index + 1;
            let mut cursor = name_start;
            while cursor < bytes.len() && bytes[cursor].is_ascii_alphabetic() {
                cursor += 1;
            }
            let name = &input[name_start..cursor];
            if VOID_TAGS.contains(&name) {
                let mut end = cursor;
                let mut quote = 0u8;
                while end < bytes.len() {
                    let byte = bytes[end];
                    if quote != 0 {
                        if byte == quote {
                            quote = 0;
                        }
                    } else if byte == b'"' || byte == b'\'' {
                        quote = byte;
                    } else if byte == b'>' {
                        break;
                    }
                    end += 1;
                }
                if end < bytes.len() {
                    let tag = normalize_boolean_attributes(&input[index..end]);
                    let self_closed = tag.ends_with('/');
                    out.push_str(&tag);
                    if !self_closed {
                        out.push_str(" /");
                    }
                    out.push('>');
                    index = end + 1;
                    continue;
                }
            }
        }
        let ch = input[index..].chars().next().expect("a byte boundary");
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn container_xml() -> String {
    concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n",
        "  <rootfiles>\n",
        "    <rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\" />\n",
        "  </rootfiles>\n",
        "</container>\n",
    )
    .to_owned()
}

/// The EPUB 3 package document. `dcterms:modified` is fixed for determinism.
fn package_opf(title: &str, lang: &str, images: &[ImageFile]) -> String {
    let mut out = String::with_capacity(512 + images.len() * 96);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(
        "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"pub-id\" xml:lang=\"",
    );
    escape_xml(&mut out, lang);
    out.push_str("\">\n  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    <dc:identifier id=\"pub-id\">");
    out.push_str(&stable_identifier(title, lang));
    out.push_str("</dc:identifier>\n    <dc:title>");
    escape_xml(&mut out, title);
    out.push_str("</dc:title>\n    <dc:language>");
    escape_xml(&mut out, lang);
    out.push_str("</dc:language>\n    <meta property=\"dcterms:modified\">2026-01-01T00:00:00Z</meta>\n");
    out.push_str("  </metadata>\n  <manifest>\n");
    out.push_str(
        "    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\" />\n",
    );
    out.push_str("    <item id=\"content\" href=\"content.xhtml\" media-type=\"application/xhtml+xml\" />\n");
    for (index, image) in images.iter().enumerate() {
        let _ = writeln!(
            out,
            "    <item id=\"img{}\" href=\"images/img-{:04}.{}\" media-type=\"{}\" />",
            index + 1,
            index + 1,
            image.extension,
            image.mime,
        );
    }
    out.push_str("  </manifest>\n  <spine>\n    <itemref idref=\"content\" />\n  </spine>\n</package>\n");
    out
}

fn nav_xhtml(title: &str, lang: &str) -> String {
    let mut out = String::with_capacity(320 + title.len());
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xml:lang=\"",
    );
    escape_xml(&mut out, lang);
    out.push_str("\">\n<head><title>Contents</title></head>\n<body>\n");
    out.push_str("<nav epub:type=\"toc\" id=\"toc\">\n  <h1>Contents</h1>\n  <ol>\n    <li><a href=\"content.xhtml\">");
    escape_xml(&mut out, title);
    out.push_str("</a></li>\n  </ol>\n</nav>\n</body>\n</html>\n");
    out
}

fn escape_xml(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
}

/// A stable URN from the title and language (FNV-1a). No clock, no randomness.
fn stable_identifier(title: &str, lang: &str) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in title.bytes().chain(std::iter::once(0)).chain(lang.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("urn:uuid:00000000-0000-0000-0000-{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetResolver, ExportedAsset};

    struct Pictures;
    impl AssetResolver for Pictures {
        fn image(&self, _src: &str, _alt: &str) -> Option<ExportedAsset> {
            // One-byte "PNG": enough to prove the data URI became a real file.
            Some(ExportedAsset::new("image/png", vec![0x89, b'P', b'N', b'G']))
        }
        fn diagram(&self, _source: &str) -> Option<ExportedAsset> {
            None
        }
    }

    fn entries(bytes: &[u8]) -> zip::ZipArchive<Cursor<&[u8]>> {
        zip::ZipArchive::new(Cursor::new(bytes)).expect("a readable EPUB")
    }

    fn read(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> String {
        let mut entry = archive.by_name(name).unwrap_or_else(|_| panic!("{name} is in the EPUB"));
        let mut text = String::new();
        use std::io::Read as _;
        entry.read_to_string(&mut text).unwrap();
        text
    }

    #[test]
    fn the_epub_is_a_valid_container_with_a_stored_mimetype_first() {
        let doc = lmdv_md::parse("# Hello\n\nA paragraph with **bold**.\n");
        let bytes = export_epub(&doc, &ExportOptions::default(), &crate::NoAssets).unwrap();
        let mut archive = entries(&bytes);

        assert!(archive.len() >= 5);
        let first = archive.by_index(0).unwrap();
        assert_eq!(first.name(), "mimetype");
        assert_eq!(first.compression(), CompressionMethod::Stored);
        assert_eq!(std::io::read_to_string(first).unwrap(), EPUB_MIME);

        let names: Vec<String> =
            (0..archive.len()).map(|index| archive.by_index(index).unwrap().name().to_owned()).collect();
        assert!(names.contains(&"META-INF/container.xml".to_owned()));
        assert!(names.contains(&"OEBPS/content.opf".to_owned()));
        assert!(names.contains(&"OEBPS/nav.xhtml".to_owned()));
        assert!(names.contains(&"OEBPS/content.xhtml".to_owned()));

        let container = read(&mut archive, "META-INF/container.xml");
        assert!(container.contains("OEBPS/content.opf"));
        let opf = read(&mut archive, "OEBPS/content.opf");
        assert!(opf.contains("version=\"3.0\""));
        assert!(opf.contains("properties=\"nav\""));
        assert!(opf.contains("<spine>") && opf.contains("itemref"));
        let xhtml = read(&mut archive, "OEBPS/content.xhtml");
        assert!(xhtml.starts_with("<?xml"));
        assert!(xhtml.contains("xmlns=\"http://www.w3.org/1999/xhtml\""));
        assert!(!xhtml.contains("<!doctype"));
        assert!(xhtml.contains("<br />") || !xhtml.contains("<br>"));
    }

    #[test]
    fn data_images_become_manifest_files_and_the_output_is_deterministic() {
        let doc = lmdv_md::parse("# Pictures\n\n![a picture](pic.png)\n");
        let opts = ExportOptions { math: true, ..ExportOptions::default() };
        let first = export_epub(&doc, &opts, &Pictures).unwrap();
        let second = export_epub(&doc, &opts, &Pictures).unwrap();
        assert_eq!(first, second, "no clock or random identifier enters the archive");

        let mut archive = entries(&first);
        let names: Vec<String> =
            (0..archive.len()).map(|index| archive.by_index(index).unwrap().name().to_owned()).collect();
        assert!(names.iter().any(|name| name.starts_with("OEBPS/images/img-0001.")), "{names:?}");
        let opf = read(&mut archive, "OEBPS/content.opf");
        assert!(opf.contains("id=\"img1\"") && opf.contains("media-type=\"image/png\""));
        let xhtml = read(&mut archive, "OEBPS/content.xhtml");
        assert!(xhtml.contains("images/img-0001.png"), "the markup points at the package file");
        assert!(!xhtml.contains("src=\"data:"), "no data URI is left in the content");
    }

    #[test]
    fn void_tags_and_css_are_xhtml_safe() {
        let html = "<!doctype html>\n<html lang=\"en\">\n<head><style>\na > b { color: red; }\n</style></head>\n<body><br><hr><img src=\"x.png\"><input type=\"checkbox\" disabled checked></body>\n</html>\n";
        let xhtml = as_xhtml(html);
        assert!(xhtml.contains("<br />"));
        assert!(xhtml.contains("<hr />"));
        assert!(xhtml.contains("<img src=\"x.png\" />"));
        assert!(xhtml.contains("disabled=\"disabled\"") && xhtml.contains("checked=\"checked\""));
        assert!(xhtml.contains("<![CDATA["));
        assert!(!xhtml.contains("<br>"));
    }
}
