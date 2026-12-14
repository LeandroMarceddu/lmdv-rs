//! Filesystem half of Markdown diagnostics (OI-223/OI-237).
//!
//! The pure findings engine lives in `lmdv-app::diagnostics`; this module only
//! gathers the small, bounded inventory it needs. A worker calls [`inventory`]
//! on the document's folder and hands the plain `(relative path, metric)` pairs
//! back, so no handler or view ever walks a directory or decodes an image.
//!
//! For images whose dimensions can be read from a bounded header probe the
//! metric is the pixel count tagged with [`IMAGE_PIXELS_FLAG`]; every other
//! entry carries its byte size. The findings engine checks a pixel budget for
//! tagged entries and falls back to the byte size (marked unverified) for the
//! rest. Both the bytes read and the time spent per inventory are capped.

use std::convert::TryInto;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use walkdir::WalkDir;

/// Deepest folder level scanned below the document folder.
const MAX_DEPTH: usize = 4;
/// Hard ceiling on inventory entries, so a huge folder cannot freeze a job.
const MAX_FILES: usize = 5_000;

/// The high bit of an inventory metric marks a verified pixel count rather
/// than a byte size. Real pixel counts and file sizes are far below 2^63.
pub const IMAGE_PIXELS_FLAG: u64 = 1u64 << 63;

/// Maximum bytes read from one image file to locate its dimensions.
const IMAGE_HEADER_BYTES: usize = 64 * 1024;
/// Maximum header bytes read across one whole inventory.
const IMAGE_HEADER_TOTAL_BYTES: usize = 8 * 1024 * 1024;
/// Wall-clock budget for all header probes in one inventory: a pathological
/// marker chain in one file cannot stall the worker past this.
const IMAGE_HEADER_TOTAL_TIME: Duration = Duration::from_millis(50);

/// Folders that are never part of a document's assets.
fn skipped(name: &str) -> bool {
    name.starts_with('.')
        || matches!(name, "node_modules" | "target" | "vendor" | "build" | "dist" | "__pycache__" | "venv" | ".git")
}

/// Extensions for which a header probe is attempted. Vector formats and
/// codecs Rune decodes behind more than a header (SVG, AVIF, HEIF, …) keep the
/// plain byte size and are reported as unverified when over the cap.
fn header_image(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(extension.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
    })
}

/// A bounded budget shared by every header probe of one inventory.
#[derive(Clone)]
struct HeaderBudget {
    remaining: usize,
    deadline: Instant,
}

impl HeaderBudget {
    fn new() -> Self {
        Self { remaining: IMAGE_HEADER_TOTAL_BYTES, deadline: Instant::now() + IMAGE_HEADER_TOTAL_TIME }
    }

    fn take(&mut self, bytes: usize) -> Option<()> {
        if Instant::now() >= self.deadline || bytes > self.remaining {
            return None;
        }
        self.remaining -= bytes;
        Some(())
    }
}

/// Lists the regular files under `root` as `(slash-separated relative path, metric)`.
///
/// `root` should be the document's parent folder. A missing or unreadable root
/// is an empty inventory rather than an error: a pasted document has no folder,
/// and its pure diagnostics still apply. Paths use `/` on every platform so the
/// findings engine can compare them with Markdown destinations verbatim.
///
/// This is worker-only I/O. Each image's header is read with a bounded budget;
/// nothing is fully decoded and nothing runs on the UI thread.
pub fn inventory(root: &Path) -> Result<Vec<(String, u64)>, io::Error> {
    let mut files = Vec::new();
    let mut budget = HeaderBudget::new();
    let walker = WalkDir::new(root).max_depth(MAX_DEPTH).follow_links(false).into_iter();
    for entry in walker {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue, // an unreadable child is simply not inventoried
        };
        if entry.file_type().is_dir() {
            // Children of skipped folders are filtered by the ancestor check
            // on their relative path below.
            continue;
        }
        if !entry.file_type().is_file() || files.len() >= MAX_FILES {
            continue;
        }
        let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
        let text = relative.to_string_lossy().replace('\\', "/");
        if text.split('/').any(skipped) {
            continue;
        }
        let size = entry.metadata().map_or(0, |meta| meta.len());
        let metric = if header_image(&text) {
            image_pixels(entry.path(), &mut budget).map_or(size, |pixels| pixels | IMAGE_PIXELS_FLAG)
        } else {
            size
        };
        files.push((text, metric));
    }
    files.sort();
    files.dedup();
    Ok(files)
}

/// Reads at most one bounded header and returns the pixel count it declares.
///
/// A short, unreadable, unsupported or over-budget header yields `None`, so
/// the caller keeps the byte size and the finding is honestly marked
/// unverified. No whole-file read happens here.
fn image_pixels(path: &Path, budget: &mut HeaderBudget) -> Option<u64> {
    let mut file = fs::File::open(path).ok()?;
    let mut header = vec![0u8; IMAGE_HEADER_BYTES];
    let read = file.read(&mut header).ok()?;
    budget.take(read)?;
    let (width, height) = dimensions_from_header(&header[..read])?;
    let pixels = (width as u64).checked_mul(height as u64)?;
    (pixels < IMAGE_PIXELS_FLAG).then_some(pixels)
}

/// Recognizes PNG, JPEG, GIF, WebP and BMP headers without decoding pixels.
///
/// Every slice is bounds-checked and the JPEG/WebP segment walks are bounded
/// by the header length, so a malformed file cannot loop or panic here.
fn dimensions_from_header(header: &[u8]) -> Option<(u32, u32)> {
    let dimensions = if header.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        if header.len() < 24 {
            return None;
        }
        Some((be32(&header[16..20]), be32(&header[20..24])))
    } else if header.starts_with(b"GIF87a") || header.starts_with(b"GIF89a") {
        if header.len() < 10 {
            return None;
        }
        Some((u16::from_le_bytes([header[6], header[7]]) as u32, u16::from_le_bytes([header[8], header[9]]) as u32))
    } else if header.len() >= 2 && header[0] == 0xff && header[1] == 0xd8 {
        jpeg_dimensions(header)
    } else if header.len() >= 12 && header.starts_with(b"RIFF") && &header[8..12] == b"WEBP" {
        webp_dimensions(header)
    } else if header.starts_with(b"BM") && header.len() >= 26 {
        let width = i32::from_le_bytes(header[18..22].try_into().ok()?).unsigned_abs();
        let height = i32::from_le_bytes(header[22..26].try_into().ok()?).unsigned_abs();
        Some((width, height))
    } else {
        None
    };
    dimensions.filter(|(width, height)| *width > 0 && *height > 0)
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn u24_le(bytes: &[u8]) -> u32 {
    u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16)
}

/// Walks JPEG segments until the first SOF marker and reads its dimensions.
fn jpeg_dimensions(header: &[u8]) -> Option<(u32, u32)> {
    let mut index = 2;
    while index + 2 <= header.len() {
        if header[index] != 0xff {
            index += 1;
            continue;
        }
        while index < header.len() && header[index] == 0xff {
            index += 1;
        }
        if index >= header.len() {
            return None;
        }
        let marker = header[index];
        index += 1;
        if marker == 0xd8 || marker == 0xd9 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length = u16::from_be_bytes(header.get(index..index + 2)?.try_into().ok()?) as usize;
        if length < 2 || index + length > header.len() {
            return None;
        }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if length < 7 {
                return None;
            }
            let height = u16::from_be_bytes(header.get(index + 3..index + 5)?.try_into().ok()?) as u32;
            let width = u16::from_be_bytes(header.get(index + 5..index + 7)?.try_into().ok()?) as u32;
            return Some((width, height));
        }
        index += length;
    }
    None
}

/// Reads WebP dimensions from the VP8X, VP8 or VP8L chunk header.
fn webp_dimensions(header: &[u8]) -> Option<(u32, u32)> {
    match header.get(12..16)? {
        b"VP8X" => Some((1 + u24_le(header.get(24..27)?), 1 + u24_le(header.get(27..30)?))),
        b"VP8 " => {
            if header.get(23..26)? != [0x9d, 0x01, 0x2a] {
                return None;
            }
            let width = u16::from_le_bytes(header.get(26..28)?.try_into().ok()?) as u32 & 0x3fff;
            let height = u16::from_le_bytes(header.get(28..30)?.try_into().ok()?) as u32 & 0x3fff;
            Some((width, height))
        }
        b"VP8L" => {
            if *header.get(20)? != 0x2f {
                return None;
            }
            let bits = header.get(21..25)?;
            let width = 1 + u32::from(bits[0]) + ((u32::from(bits[1]) & 0x3f) << 8);
            let height =
                1 + (u32::from(bits[1]) >> 6) + (u32::from(bits[2]) << 2) + ((u32::from(bits[3]) & 0x0f) << 10);
            Some((width, height))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_is_relative_sorted_and_bounded_to_files() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("note.md"), b"# Note\n").unwrap();
        std::fs::write(root.join("assets/pic.png"), b"png").unwrap();
        std::fs::write(root.join(".hidden/secret.md"), b"no").unwrap();
        std::fs::write(root.join("node_modules/dep.md"), b"no").unwrap();

        let files = inventory(root).unwrap();
        assert_eq!(files, vec![("assets/pic.png".to_owned(), 3), ("note.md".to_owned(), 7)]);
    }

    #[test]
    fn a_missing_root_is_an_empty_inventory() {
        let temp = tempfile::TempDir::new().unwrap();
        assert!(inventory(&temp.path().join("gone")).unwrap().is_empty());
    }

    #[test]
    fn a_tiny_png_header_yields_verified_pixels() {
        // 24-byte IHDR claiming 10000x10000 = 100 MP, with no pixel data.
        let mut header = vec![0u8; 24];
        header[..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        header[16..20].copy_from_slice(&10000u32.to_be_bytes());
        header[20..24].copy_from_slice(&10000u32.to_be_bytes());
        let (width, height) = dimensions_from_header(&header).unwrap();
        assert_eq!((width, height), (10000, 10000));
        assert_eq!(u64::from(width) * u64::from(height), 100_000_000);
    }

    #[test]
    fn gif_jpeg_webp_and_bmp_headers_are_recognized() {
        let gif = b"GIF89a\x0a\x00\x14\x00";
        assert_eq!(dimensions_from_header(gif), Some((10, 20)));

        let mut jpeg = vec![0u8; 21];
        jpeg[..11].copy_from_slice(&[0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0x2c, 0x01, 0x2c]);
        assert_eq!(dimensions_from_header(&jpeg), Some((300, 44)));
        jpeg[3] = 0xd9; // EOI before any SOF
        assert_eq!(dimensions_from_header(&jpeg), None);

        let mut webp = vec![0u8; 30];
        webp[..4].copy_from_slice(b"RIFF");
        webp[8..12].copy_from_slice(b"WEBP");
        webp[12..16].copy_from_slice(b"VP8X");
        webp[24..27].copy_from_slice(&[0x09, 0x00, 0x00]); // width - 1 = 9
        webp[27..30].copy_from_slice(&[0x13, 0x00, 0x00]); // height - 1 = 19
        assert_eq!(dimensions_from_header(&webp), Some((10, 20)));
    }

    #[test]
    fn inventory_encodes_verified_pixels_for_a_tiny_header_file() {
        let temp = tempfile::TempDir::new().unwrap();
        let mut header = vec![0u8; 24];
        header[..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        header[16..20].copy_from_slice(&5000u32.to_be_bytes());
        header[20..24].copy_from_slice(&5000u32.to_be_bytes());
        std::fs::write(temp.path().join("tiny.png"), &header).unwrap();

        let files = inventory(temp.path()).unwrap();
        let (_, metric) = files.iter().find(|(path, _)| path == "tiny.png").expect("the tiny image");
        assert_eq!(*metric, 25_000_000 | IMAGE_PIXELS_FLAG, "a 24-byte header yields 25 MP, not 24 bytes");
    }

    #[test]
    fn malformed_headers_fall_back_without_panicking() {
        assert_eq!(dimensions_from_header(b""), None);
        assert_eq!(dimensions_from_header(b"png"), None);
        assert_eq!(dimensions_from_header(&[0xff, 0xd8, 0xff]), None);
        assert_eq!(dimensions_from_header(b"RIFF____WEBPVP8X"), None);
    }
}
