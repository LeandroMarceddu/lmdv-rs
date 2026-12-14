//! Filesystem half of Markdown diagnostics (OI-223/OI-237/OI-240/OI-241).
//!
//! The pure findings engine lives in `lmdv-app::diagnostics`; this module only
//! gathers the small, bounded inventory it needs. A worker calls [`inventory`]
//! on the document's folder and hands the plain `(relative path, metric)` pairs
//! back, so no handler or view ever walks a directory or decodes an image.
//!
//! Symlinks are followed the same way the app's link resolver follows them:
//! every logical entry is canonicalized, followed targets are inventoried under
//! their logical relative paths, and only a genuinely missing target is
//! skipped. Ancestor cycles and total traversal are capped.
//!
//! For images the metric is the pixel count of a bounded header probe tagged
//! with [`IMAGE_PIXELS_FLAG`]; a truncated or malformed header is tagged with
//! [`IMAGE_MALFORMED_FLAG`] and carries the byte size in its low bits. PNG,
//! JPEG, WebP, GIF, BMP, ICO and SVG are parsed without decoding pixels. Both
//! the bytes read and the time spent per inventory are capped.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Deepest folder level scanned below the document folder.
const MAX_DEPTH: usize = 4;
/// Hard ceiling on inventory entries, so a huge folder cannot freeze a job.
const MAX_FILES: usize = 5_000;
/// Hard ceiling on directory entries examined, including directories, links
/// and skipped names, so a symlink fan-out cannot stall the worker.
const MAX_EXAMINED: usize = 20_000;

/// The high bit of an inventory metric marks a verified pixel count rather
/// than a byte size. Real pixel counts and file sizes are far below 2^63.
pub const IMAGE_PIXELS_FLAG: u64 = 1u64 << 63;
/// The next bit marks an image whose bounded header is genuinely truncated or
/// malformed. The low bits carry its byte size.
pub const IMAGE_MALFORMED_FLAG: u64 = 1u64 << 62;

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

/// Extensions for which a bounded header probe is attempted: every picture
/// format the diagnostics engine verifies (OI-241). Other formats keep their
/// plain byte size.
fn header_image(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(
            extension.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg"
        )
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

    fn expired(&self) -> bool {
        self.remaining == 0 || Instant::now() >= self.deadline
    }
}

/// Lists the regular files under `root` as `(slash-separated relative path, metric)`.
///
/// `root` should be the document's parent folder. A missing or unreadable root
/// is an empty inventory rather than an error: a pasted document has no folder,
/// and its pure diagnostics still apply. Paths use `/` on every platform so the
/// findings engine can compare them with Markdown destinations verbatim.
///
/// Symlinked files and directories are followed and listed under their logical
/// relative paths, matching [`crate::path_policy::resolve_document_link`], which
/// follows and canonicalizes a link before reporting it missing. A broken link
/// is omitted; a cycle is skipped using the canonical ancestor chain.
///
/// This is worker-only I/O. Each image's header is read with a bounded budget;
/// nothing is fully decoded and nothing runs on the UI thread.
pub fn inventory(root: &Path) -> Result<Vec<(String, u64)>, io::Error> {
    let mut files = Vec::new();
    let Ok(canonical_root) = fs::canonicalize(root) else {
        return Ok(files);
    };
    if !canonical_root.is_dir() {
        return Ok(files);
    }
    let mut budget = HeaderBudget::new();
    let mut stack: Vec<(PathBuf, String, usize, Vec<PathBuf>)> =
        vec![(root.to_path_buf(), String::new(), 0, vec![canonical_root])];
    let mut examined = 0usize;
    'walk: while let Some((directory, relative_dir, depth, ancestors)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries {
            if examined >= MAX_EXAMINED || files.len() >= MAX_FILES {
                break 'walk;
            }
            examined += 1;
            let Ok(entry) = entry else {
                continue;
            };
            let file_name = entry.file_name();
            let name = file_name.to_string_lossy();
            if name.is_empty() || skipped(&name) {
                continue;
            }
            let logical = entry.path();
            // Follow symlinks the way the app resolver does: canonicalize the
            // spelling and inspect the target's metadata. A missing or
            // unreadable target is the only case skipped here.
            let Ok(canonical) = fs::canonicalize(&logical) else {
                continue;
            };
            let Ok(metadata) = fs::metadata(&canonical) else {
                continue;
            };
            let relative = if relative_dir.is_empty() { name.into_owned() } else { format!("{relative_dir}/{name}") };
            let child_depth = depth + 1;
            if metadata.is_dir() {
                if child_depth >= MAX_DEPTH || ancestors.contains(&canonical) {
                    continue;
                }
                let mut next_ancestors = ancestors.clone();
                next_ancestors.push(canonical);
                stack.push((logical, relative, child_depth, next_ancestors));
            } else if metadata.is_file() {
                if child_depth > MAX_DEPTH {
                    continue;
                }
                let size = metadata.len();
                let metric = if header_image(&relative) { image_metric(&canonical, size, &mut budget) } else { size };
                files.push((relative, metric));
            }
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

/// Encodes one image's inventory metric from its bounded header probe.
fn image_metric(canonical: &Path, size: u64, budget: &mut HeaderBudget) -> u64 {
    match probe_image(canonical, budget) {
        ImageProbe::Pixels(pixels) => pixels | IMAGE_PIXELS_FLAG,
        ImageProbe::Malformed => (size & (IMAGE_MALFORMED_FLAG - 1)) | IMAGE_MALFORMED_FLAG,
        ImageProbe::Unavailable => size,
    }
}

/// The result of reading one bounded image header.
enum ImageProbe {
    Pixels(u64),
    Malformed,
    Unavailable,
}

/// Reads at most one bounded header and returns its verified pixel count, a
/// malformed verdict, or `Unavailable` when the file could not be read within
/// the probe budget (which is never reported as malformed).
fn probe_image(path: &Path, budget: &mut HeaderBudget) -> ImageProbe {
    if budget.expired() {
        return ImageProbe::Unavailable;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return ImageProbe::Unavailable;
    };
    let file_len = file.metadata().ok().map(|metadata| metadata.len());
    let cap = IMAGE_HEADER_BYTES.min(budget.remaining);
    if cap == 0 {
        return ImageProbe::Unavailable;
    }
    let mut header = Vec::with_capacity(cap);
    if (&mut file).take(cap as u64).read_to_end(&mut header).is_err() {
        return ImageProbe::Unavailable;
    }
    if budget.take(header.len()).is_none() {
        return ImageProbe::Unavailable;
    }
    let eof = header.len() < cap || file_len.is_none_or(|len| len <= header.len() as u64);
    match parse_image_header(&header, eof) {
        HeaderParse::Dimensions(width, height) => {
            let pixels = u64::from(width).saturating_mul(u64::from(height)).min(IMAGE_PIXELS_FLAG - 1);
            ImageProbe::Pixels(pixels)
        }
        HeaderParse::Malformed => ImageProbe::Malformed,
        HeaderParse::Incomplete => ImageProbe::Unavailable,
    }
}

/// What a bounded header parse proved about an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeaderParse {
    Dimensions(u32, u32),
    /// The prefix (and, when `eof` is true, the whole file) is truncated or
    /// structurally malformed.
    Malformed,
    /// The bounded window ended before the parser could decide, but the file
    /// still has more bytes: do not call this malformed.
    Incomplete,
}

impl HeaderParse {
    fn short(eof: bool) -> Self {
        if eof { Self::Malformed } else { Self::Incomplete }
    }
}

/// Recognizes the bounded header of every supported picture format.
///
/// Detection is by magic bytes so a mislabeled extension still finds its real
/// format; SVG is the XML fallback. Every slice is bounds-checked and every
/// segment walk is bounded by the header length, so malformed input cannot
/// loop or panic here.
fn parse_image_header(header: &[u8], eof: bool) -> HeaderParse {
    const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if header.starts_with(&PNG_SIGNATURE) {
        return png_header(header, eof);
    }
    if !header.is_empty() && header.len() < PNG_SIGNATURE.len() && PNG_SIGNATURE.starts_with(header) {
        return HeaderParse::short(eof);
    }
    if header.starts_with(b"GIF") {
        return gif_header(header, eof);
    }
    if header.len() >= 2 && header[0] == 0xff && header[1] == 0xd8 {
        return jpeg_header(header, eof);
    }
    if header == [0xff] {
        return HeaderParse::short(eof);
    }
    if header.starts_with(b"RIFF") {
        return webp_header(header, eof);
    }
    if header.starts_with(b"BM") {
        return bmp_header(header, eof);
    }
    if header.len() >= 4 && header[0] == 0 && header[1] == 0 && matches!(header[2], 1 | 2) && header[3] == 0 {
        return ico_header(header, eof);
    }
    if !header.is_empty() && header.len() < 4 && header[0] == 0 && header.get(1).is_none_or(|byte| *byte == 0) {
        return HeaderParse::short(eof);
    }
    svg_header(header, eof)
}

/// Parses PNG's IHDR dimensions from a bounded header (24 bytes enough for the
/// probe; pixel data is never read).
fn png_header(header: &[u8], eof: bool) -> HeaderParse {
    if header.len() < 24 {
        return HeaderParse::short(eof);
    }
    let width = be32(&header[16..20]);
    let height = be32(&header[20..24]);
    if width == 0 || height == 0 {
        return HeaderParse::Malformed;
    }
    HeaderParse::Dimensions(width, height)
}

/// Parses GIF's logical screen dimensions.
fn gif_header(header: &[u8], eof: bool) -> HeaderParse {
    if header.len() < 6 {
        return HeaderParse::short(eof);
    }
    if !header.starts_with(b"GIF87a") && !header.starts_with(b"GIF89a") {
        return HeaderParse::Malformed;
    }
    if header.len() < 10 {
        return HeaderParse::short(eof);
    }
    let width = u16::from_le_bytes([header[6], header[7]]) as u32;
    let height = u16::from_le_bytes([header[8], header[9]]) as u32;
    if width == 0 || height == 0 { HeaderParse::Malformed } else { HeaderParse::Dimensions(width, height) }
}

/// Parses BMP's DIB width and height (top-down bitmaps store a negative height).
fn bmp_header(header: &[u8], eof: bool) -> HeaderParse {
    if header.len() < 26 {
        return HeaderParse::short(eof);
    }
    let width = i32::from_le_bytes([header[18], header[19], header[20], header[21]]).unsigned_abs();
    let height = i32::from_le_bytes([header[22], header[23], header[24], header[25]]).unsigned_abs();
    if width == 0 || height == 0 { HeaderParse::Malformed } else { HeaderParse::Dimensions(width, height) }
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn u24_le(bytes: &[u8]) -> u32 {
    u32::from(bytes[0]) | (u32::from(bytes[1]) << 8) | (u32::from(bytes[2]) << 16)
}

/// Walks JPEG segments until the first SOF marker and reads its dimensions.
fn jpeg_header(header: &[u8], eof: bool) -> HeaderParse {
    let mut index = 2;
    loop {
        if index + 2 > header.len() {
            return HeaderParse::short(eof);
        }
        if header[index] != 0xff {
            index += 1;
            continue;
        }
        while index < header.len() && header[index] == 0xff {
            index += 1;
        }
        if index >= header.len() {
            return HeaderParse::short(eof);
        }
        let marker = header[index];
        index += 1;
        match marker {
            0x00 | 0x01 | 0xd8 | 0xd0..=0xd7 => continue,
            // End of image or start of scan before any SOF: no dimensions.
            0xd9 | 0xda => return HeaderParse::Malformed,
            _ => {}
        }
        if index + 2 > header.len() {
            return HeaderParse::short(eof);
        }
        let length = u16::from_be_bytes([header[index], header[index + 1]]) as usize;
        if length < 2 {
            return HeaderParse::Malformed;
        }
        let next = index + length;
        if next > header.len() {
            return HeaderParse::short(eof);
        }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            if length < 7 {
                return HeaderParse::Malformed;
            }
            let height = u16::from_be_bytes([header[index + 3], header[index + 4]]) as u32;
            let width = u16::from_be_bytes([header[index + 5], header[index + 6]]) as u32;
            if width == 0 || height == 0 {
                return HeaderParse::Malformed;
            }
            return HeaderParse::Dimensions(width, height);
        }
        index = next;
    }
}

/// Reads WebP dimensions from the VP8X, VP8 or VP8L chunk header.
fn webp_header(header: &[u8], eof: bool) -> HeaderParse {
    if header.len() < 12 {
        return HeaderParse::short(eof);
    }
    if &header[8..12] != b"WEBP" {
        return HeaderParse::Malformed;
    }
    if header.len() < 16 {
        return HeaderParse::short(eof);
    }
    let dimensions = match &header[12..16] {
        b"VP8X" => {
            if header.len() < 30 {
                return HeaderParse::short(eof);
            }
            (1 + u24_le(&header[24..27]), 1 + u24_le(&header[27..30]))
        }
        b"VP8 " => {
            if header.len() < 30 {
                return HeaderParse::short(eof);
            }
            if header[23..26] != [0x9d, 0x01, 0x2a] {
                return HeaderParse::Malformed;
            }
            let width = u16::from_le_bytes([header[26], header[27]]) as u32 & 0x3fff;
            let height = u16::from_le_bytes([header[28], header[29]]) as u32 & 0x3fff;
            (width, height)
        }
        b"VP8L" => {
            if header.len() < 25 {
                return HeaderParse::short(eof);
            }
            if header[20] != 0x2f {
                return HeaderParse::Malformed;
            }
            let bits = &header[21..25];
            let width = 1 + u32::from(bits[0]) + ((u32::from(bits[1]) & 0x3f) << 8);
            let height =
                1 + (u32::from(bits[1]) >> 6) + (u32::from(bits[2]) << 2) + ((u32::from(bits[3]) & 0x0f) << 10);
            (width, height)
        }
        _ => return HeaderParse::Malformed,
    };
    if dimensions.0 == 0 || dimensions.1 == 0 {
        HeaderParse::Malformed
    } else {
        HeaderParse::Dimensions(dimensions.0, dimensions.1)
    }
}

/// Parses the dimensions of the largest complete frame in an ICO/CUR directory.
/// A zero width or height byte means 256 pixels, as the format specifies.
fn ico_header(header: &[u8], eof: bool) -> HeaderParse {
    if header.len() < 6 {
        return HeaderParse::short(eof);
    }
    let reserved = u16::from_le_bytes([header[0], header[1]]);
    let kind = u16::from_le_bytes([header[2], header[3]]);
    let count = u16::from_le_bytes([header[4], header[5]]) as usize;
    if reserved != 0 || !matches!(kind, 1 | 2) || count == 0 {
        return HeaderParse::Malformed;
    }
    let complete = (header.len().saturating_sub(6) / 16).min(count);
    if complete == 0 {
        return HeaderParse::short(eof);
    }
    if complete < count && eof {
        return HeaderParse::Malformed;
    }
    let mut width = 0u32;
    let mut height = 0u32;
    for index in 0..complete {
        let offset = 6 + index * 16;
        let frame_width = match header[offset] {
            0 => 256,
            value => u32::from(value),
        };
        let frame_height = match header[offset + 1] {
            0 => 256,
            value => u32::from(value),
        };
        width = width.max(frame_width);
        height = height.max(frame_height);
    }
    if width == 0 || height == 0 { HeaderParse::Malformed } else { HeaderParse::Dimensions(width, height) }
}

/// A parsed SVG width/height value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SvgLength {
    Pixels(u32),
    /// Percentages and font/relative units depend on the viewport, so they
    /// fall back to `viewBox` rather than declaring the SVG malformed.
    Relative,
}

/// Parses an SVG `width`/`height` attribute value.
fn parse_svg_length(value: &str) -> Option<SvgLength> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (number, suffix) = split_svg_number(trimmed);
    if number.is_empty() {
        return None;
    }
    let parsed: f64 = number.parse().ok()?;
    if !parsed.is_finite() || parsed < 0.0 {
        return None;
    }
    let unit = suffix.trim().to_ascii_lowercase();
    if unit == "%" {
        return Some(SvgLength::Relative);
    }
    if unit.is_empty() || unit == "px" {
        let pixels = parsed.ceil();
        if pixels <= 0.0 || pixels > f64::from(u32::MAX) {
            return None;
        }
        Some(SvgLength::Pixels(pixels as u32))
    } else if unit.chars().all(|character| character.is_ascii_alphabetic()) {
        Some(SvgLength::Relative)
    } else {
        None
    }
}

/// Splits a leading SVG number (sign, digits, fraction, exponent) from its unit.
fn split_svg_number(text: &str) -> (&str, &str) {
    let bytes = text.as_bytes();
    let mut index = 0;
    if index < bytes.len() && matches!(bytes[index], b'+' | b'-') {
        index += 1;
    }
    let mut digits = false;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
        digits = true;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            digits = true;
        }
    }
    if !digits {
        return ("", text);
    }
    if index < bytes.len() && matches!(bytes[index], b'e' | b'E') {
        let mut exponent = index + 1;
        if exponent < bytes.len() && matches!(bytes[exponent], b'+' | b'-') {
            exponent += 1;
        }
        let start = exponent;
        while exponent < bytes.len() && bytes[exponent].is_ascii_digit() {
            exponent += 1;
        }
        if exponent > start {
            index = exponent;
        }
    }
    (&text[..index], &text[index..])
}

/// Parses an SVG `viewBox` into its width and height.
fn parse_svg_view_box(value: &str) -> Option<(u32, u32)> {
    let mut numbers = Vec::with_capacity(4);
    for part in value.split(|character: char| character.is_ascii_whitespace() || character == ',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let number: f64 = part.parse().ok()?;
        if !number.is_finite() {
            return None;
        }
        numbers.push(number);
        if numbers.len() > 4 {
            return None;
        }
    }
    if numbers.len() != 4 {
        return None;
    }
    let (width, height) = (numbers[2].ceil(), numbers[3].ceil());
    if width <= 0.0 || height <= 0.0 || width > f64::from(u32::MAX) || height > f64::from(u32::MAX) {
        return None;
    }
    Some((width as u32, height as u32))
}

fn skip_xml_space(bytes: &[u8], index: &mut usize) {
    while *index < bytes.len() && bytes[*index].is_ascii_whitespace() {
        *index += 1;
    }
}

fn is_xml_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-' | b'.')
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

/// Whether the bounded remainder contains a complete `</svg ...>` close tag.
fn has_svg_close_tag(bytes: &[u8]) -> bool {
    let mut offset = 0;
    while let Some(position) = find_bytes(&bytes[offset..], b"</svg") {
        let mut cursor = offset + position + 5;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'>' {
            return true;
        }
        offset += position + 5;
    }
    false
}

/// Parses an SVG's root `<svg>` tag from the bounded prefix and takes its
/// dimensions from `width`/`height`, falling back to `viewBox` (and the SVG
/// default 300×150 when neither names an absolute size). A truncated or
/// syntactically malformed root is reported only when the file really ended or
/// the malformed structure is inside the bounded prefix.
fn svg_header(header: &[u8], eof: bool) -> HeaderParse {
    let bytes = header.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(header);
    if bytes.is_empty() {
        return HeaderParse::short(eof);
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) if !eof && error.error_len().is_none() => match std::str::from_utf8(&bytes[..error.valid_up_to()]) {
            Ok(text) => text,
            Err(_) => return HeaderParse::Malformed,
        },
        Err(_) => return HeaderParse::Malformed,
    };
    let bytes = text.as_bytes();
    let mut index = 0usize;
    // Skip the XML prolog: declarations, comments, DOCTYPE and processing
    // instructions before the root element.
    loop {
        skip_xml_space(bytes, &mut index);
        if index >= bytes.len() {
            return HeaderParse::short(eof);
        }
        if bytes[index] != b'<' {
            return HeaderParse::Malformed;
        }
        let rest = &bytes[index..];
        if rest.starts_with(b"<?") {
            let Some(end) = find_bytes(rest, b"?>") else {
                return HeaderParse::short(eof);
            };
            index += end + 2;
            continue;
        }
        if rest.starts_with(b"<!--") {
            let Some(end) = find_bytes(rest, b"-->") else {
                return HeaderParse::short(eof);
            };
            index += end + 3;
            continue;
        }
        if rest.starts_with(b"<!") {
            let mut cursor = index + 2;
            let mut quote = None;
            let mut brackets = 0usize;
            let mut end = None;
            while cursor < bytes.len() {
                let byte = bytes[cursor];
                if let Some(open) = quote {
                    if byte == open {
                        quote = None;
                    }
                } else {
                    match byte {
                        b'"' | b'\'' => quote = Some(byte),
                        b'[' => brackets += 1,
                        b']' => brackets = brackets.saturating_sub(1),
                        b'>' if brackets == 0 => {
                            end = Some(cursor);
                            break;
                        }
                        _ => {}
                    }
                }
                cursor += 1;
            }
            let Some(end) = end else {
                return HeaderParse::short(eof);
            };
            index = end + 1;
            continue;
        }
        break;
    }
    if index + 1 >= bytes.len() {
        return HeaderParse::short(eof);
    }
    let mut cursor = index + 1;
    let name_start = cursor;
    while cursor < bytes.len() && is_xml_name_byte(bytes[cursor]) {
        cursor += 1;
    }
    if cursor == bytes.len() {
        return HeaderParse::short(eof);
    }
    if &bytes[name_start..cursor] != b"svg" {
        return HeaderParse::Malformed;
    }
    let mut width_attr: Option<&str> = None;
    let mut height_attr: Option<&str> = None;
    let mut view_box_attr: Option<&str> = None;
    let mut self_closing = false;
    loop {
        skip_xml_space(bytes, &mut cursor);
        if cursor >= bytes.len() {
            return HeaderParse::short(eof);
        }
        match bytes[cursor] {
            b'>' => {
                cursor += 1;
                break;
            }
            b'/' => {
                if cursor + 1 >= bytes.len() {
                    return HeaderParse::short(eof);
                }
                if bytes[cursor + 1] != b'>' {
                    return HeaderParse::Malformed;
                }
                cursor += 2;
                self_closing = true;
                break;
            }
            _ => {}
        }
        let attr_start = cursor;
        while cursor < bytes.len() && is_xml_name_byte(bytes[cursor]) {
            cursor += 1;
        }
        if cursor == attr_start {
            return HeaderParse::Malformed;
        }
        if cursor >= bytes.len() {
            return HeaderParse::short(eof);
        }
        let attr_name = &text[attr_start..cursor];
        skip_xml_space(bytes, &mut cursor);
        if cursor >= bytes.len() {
            return HeaderParse::short(eof);
        }
        if bytes[cursor] != b'=' {
            return HeaderParse::Malformed;
        }
        cursor += 1;
        skip_xml_space(bytes, &mut cursor);
        if cursor >= bytes.len() {
            return HeaderParse::short(eof);
        }
        let value: &str;
        let quote = bytes[cursor];
        if quote == b'"' || quote == b'\'' {
            cursor += 1;
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor] != quote {
                cursor += 1;
            }
            if cursor >= bytes.len() {
                return HeaderParse::short(eof);
            }
            value = &text[start..cursor];
            cursor += 1;
        } else {
            let start = cursor;
            while cursor < bytes.len()
                && !bytes[cursor].is_ascii_whitespace()
                && bytes[cursor] != b'>'
                && bytes[cursor] != b'/'
            {
                cursor += 1;
            }
            if cursor == start {
                return HeaderParse::Malformed;
            }
            value = &text[start..cursor];
        }
        match attr_name {
            "width" => width_attr = Some(value),
            "height" => height_attr = Some(value),
            "viewBox" | "viewbox" => view_box_attr = Some(value),
            _ => {}
        }
    }
    let mut invalid_dimension = false;
    let parsed_width = match width_attr {
        None => None,
        Some(value) => match parse_svg_length(value) {
            Some(SvgLength::Pixels(pixels)) => Some(pixels),
            Some(SvgLength::Relative) => None,
            None => {
                invalid_dimension = true;
                None
            }
        },
    };
    let parsed_height = match height_attr {
        None => None,
        Some(value) => match parse_svg_length(value) {
            Some(SvgLength::Pixels(pixels)) => Some(pixels),
            Some(SvgLength::Relative) => None,
            None => {
                invalid_dimension = true;
                None
            }
        },
    };
    if invalid_dimension {
        return HeaderParse::Malformed;
    }
    let view_box = match view_box_attr {
        None => None,
        Some(value) => match parse_svg_view_box(value) {
            Some(dimensions) => Some(dimensions),
            None => return HeaderParse::Malformed,
        },
    };
    let (width, height) = match (parsed_width, parsed_height) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => view_box.unwrap_or((width, 150)),
        (None, Some(height)) => view_box.unwrap_or((300, height)),
        (None, None) => view_box.unwrap_or((300, 150)),
    };
    if !self_closing && eof && !has_svg_close_tag(&bytes[cursor..]) {
        return HeaderParse::Malformed;
    }
    if width == 0 || height == 0 { HeaderParse::Malformed } else { HeaderParse::Dimensions(width, height) }
}

/// Recognizes the supported image headers without decoding pixels; the
/// wrapper keeps the older test-friendly signature while the worker uses
/// [`parse_image_header`] so it can distinguish a truncated file from an
/// unparsed bounded prefix.
#[cfg(test)]
fn dimensions_from_header(header: &[u8]) -> Option<(u32, u32)> {
    match parse_image_header(header, true) {
        HeaderParse::Dimensions(width, height) => Some((width, height)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut header = vec![0u8; 24];
        header[..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        header[12..16].copy_from_slice(b"IHDR");
        header[16..20].copy_from_slice(&width.to_be_bytes());
        header[20..24].copy_from_slice(&height.to_be_bytes());
        header
    }

    fn ico_header(width: u8, height: u8) -> Vec<u8> {
        let mut header = vec![0u8; 22];
        header[2..4].copy_from_slice(&1u16.to_le_bytes());
        header[4..6].copy_from_slice(&1u16.to_le_bytes());
        header[6] = width;
        header[7] = height;
        header
    }

    #[test]
    fn inventory_is_relative_sorted_and_bounded_to_files() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("note.md"), b"# Note\n").unwrap();
        std::fs::write(root.join("assets/data.bin"), b"png").unwrap();
        std::fs::write(root.join(".hidden/secret.md"), b"no").unwrap();
        std::fs::write(root.join("node_modules/dep.md"), b"no").unwrap();

        let files = inventory(root).unwrap();
        assert_eq!(files, vec![("assets/data.bin".to_owned(), 3), ("note.md".to_owned(), 7)]);
    }

    #[test]
    fn a_missing_root_is_an_empty_inventory() {
        let temp = tempfile::TempDir::new().unwrap();
        assert!(inventory(&temp.path().join("gone")).unwrap().is_empty());
    }

    #[test]
    fn a_tiny_png_header_yields_verified_pixels() {
        // 24-byte IHDR claiming 10000x10000 = 100 MP, with no pixel data.
        let header = png_header(10000, 10000);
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

        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&(-32i32).to_le_bytes());
        bmp[22..26].copy_from_slice(&48i32.to_le_bytes());
        assert_eq!(dimensions_from_header(&bmp), Some((32, 48)));
    }

    #[test]
    fn inventory_encodes_verified_pixels_for_a_tiny_header_file() {
        let temp = tempfile::TempDir::new().unwrap();
        std::fs::write(temp.path().join("tiny.png"), png_header(5000, 5000)).unwrap();

        let files = inventory(temp.path()).unwrap();
        let (_, metric) = files.iter().find(|(path, _)| path == "tiny.png").expect("the tiny image");
        assert_eq!(*metric, 25_000_000 | IMAGE_PIXELS_FLAG, "a 24-byte header yields 25 MP, not 24 bytes");
    }

    #[test]
    fn a_valid_large_dimension_tiny_file_yields_verified_pixels() {
        let temp = tempfile::TempDir::new().unwrap();
        std::fs::write(temp.path().join("huge.png"), png_header(10_000, 10_000)).unwrap();

        let files = inventory(temp.path()).unwrap();
        assert_eq!(files, vec![("huge.png".to_owned(), 100_000_000 | IMAGE_PIXELS_FLAG)]);
    }

    #[test]
    fn truncated_png_and_malformed_svg_are_flagged_malformed_with_byte_size() {
        let temp = tempfile::TempDir::new().unwrap();
        let mut png = png_header(100, 100);
        png.truncate(12);
        let svg = br#"<svg width="100""#;
        std::fs::write(temp.path().join("bad.png"), &png).unwrap();
        std::fs::write(temp.path().join("bad.svg"), svg).unwrap();

        let files = inventory(temp.path()).unwrap();
        let map: BTreeMap<_, _> = files.into_iter().collect();
        assert_eq!(map["bad.png"], png.len() as u64 | IMAGE_MALFORMED_FLAG);
        assert_eq!(map["bad.svg"], svg.len() as u64 | IMAGE_MALFORMED_FLAG);
    }

    #[test]
    fn ico_headers_report_frame_dimensions() {
        assert_eq!(dimensions_from_header(&ico_header(32, 16)), Some((32, 16)));
        assert_eq!(dimensions_from_header(&ico_header(0, 0)), Some((256, 256)));

        let temp = tempfile::TempDir::new().unwrap();
        std::fs::write(temp.path().join("app.ico"), ico_header(0, 0)).unwrap();
        let files = inventory(temp.path()).unwrap();
        assert_eq!(files, vec![("app.ico".to_owned(), 65_536 | IMAGE_PIXELS_FLAG)]);
    }

    #[test]
    fn svg_dimensions_come_from_width_height_or_viewbox() {
        let attrs = br#"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="480"></svg>"#;
        assert_eq!(dimensions_from_header(attrs), Some((640, 480)));
        let view_box = br#"<?xml version="1.0"?><svg viewBox="0 0 100 50"><rect/></svg>"#;
        assert_eq!(dimensions_from_header(view_box), Some((100, 50)));
        let percent = br#"<svg width="100%" height="100%" viewBox="0,0,20,30"/>"#;
        assert_eq!(dimensions_from_header(percent), Some((20, 30)));
        assert_eq!(dimensions_from_header(br#"<svg width="oops" height="nope"></svg>"#), None);
        assert_eq!(dimensions_from_header(br#"<svg width="10" height="10">"#), None);
        assert_eq!(dimensions_from_header(br#"<svg width="10" height="10"><rect/></svg"#), None);
    }

    #[test]
    fn an_incomplete_bounded_prefix_is_not_called_malformed() {
        let temp = tempfile::TempDir::new().unwrap();
        let mut svg = Vec::from(&b"<!--"[..]);
        svg.extend(std::iter::repeat_n(b'x', IMAGE_HEADER_BYTES + 1024));
        svg.extend_from_slice(b"--><svg width=\"10\" height=\"10\"></svg>");
        std::fs::write(temp.path().join("large-comment.svg"), &svg).unwrap();

        let files = inventory(temp.path()).unwrap();
        assert_eq!(files, vec![("large-comment.svg".to_owned(), svg.len() as u64)]);
    }

    #[test]
    fn malformed_headers_fall_back_without_panicking() {
        assert_eq!(dimensions_from_header(b""), None);
        assert_eq!(dimensions_from_header(b"png"), None);
        assert_eq!(dimensions_from_header(&[0xff, 0xd8, 0xff]), None);
        assert_eq!(dimensions_from_header(b"RIFF____WEBPVP8X"), None);
    }

    #[cfg(unix)]
    #[test]
    fn inventory_follows_symlinked_files_and_directories_with_logical_paths() {
        use std::os::unix::fs::symlink;

        let root = tempfile::TempDir::new().unwrap();
        let outside = tempfile::TempDir::new().unwrap();
        std::fs::write(outside.path().join("note.md"), b"# real\n").unwrap();
        std::fs::create_dir_all(outside.path().join("pics")).unwrap();
        std::fs::write(outside.path().join("pics/pic.png"), png_header(400, 300)).unwrap();
        std::fs::write(root.path().join("real.pdf"), b"%PDF").unwrap();

        symlink(outside.path().join("note.md"), root.path().join("linked.md")).unwrap();
        symlink(outside.path().join("pics"), root.path().join("linked-dir")).unwrap();
        symlink(root.path().join("real.pdf"), root.path().join("alias.pdf")).unwrap();
        symlink(root.path().join("missing.md"), root.path().join("broken.md")).unwrap();

        let files = inventory(root.path()).unwrap();
        let map: BTreeMap<_, _> = files.into_iter().collect();
        assert_eq!(map["linked.md"], 7, "a symlinked file is inventoried under its logical name");
        assert_eq!(
            map["linked-dir/pic.png"],
            120_000 | IMAGE_PIXELS_FLAG,
            "a symlinked directory's children are inventoried under the logical path"
        );
        assert_eq!(map["alias.pdf"], 4);
        assert_eq!(map["real.pdf"], 4);
        assert!(!map.contains_key("broken.md"), "a genuinely missing target stays absent");
    }

    #[cfg(unix)]
    #[test]
    fn inventory_guards_symlink_cycles() {
        use std::os::unix::fs::symlink;

        let root = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(root.path().join("a/b")).unwrap();
        std::fs::write(root.path().join("a/file.md"), b"x").unwrap();
        symlink(root.path().join("a"), root.path().join("a/self")).unwrap();
        symlink(root.path().join("a"), root.path().join("a/b/loop")).unwrap();

        let files = inventory(root.path()).unwrap();
        assert!(files.iter().any(|(path, _)| path == "a/file.md"));
        assert!(files.iter().all(|(path, _)| !path.contains("self") && !path.contains("loop")));
        assert!(files.len() < 100, "cycles must not fan out the inventory");
    }
}
