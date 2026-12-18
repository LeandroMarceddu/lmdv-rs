//! Local `<track>` subtitles for document `<video>`/`<audio>` (M-28).
//!
//! A track's `src` is resolved against the document folder with the same
//! local-only rule as media itself, then read off the UI thread through
//! [`lmdv_io::PathPolicy::read_asset`] with a 2 MiB size cap. WebVTT is the
//! primary format (`WEBVTT` header, `hh:mm:ss.mmm` or `mm:ss.mmm` timings,
//! cue settings, multi-line text, `NOTE`/`STYLE`/`REGION` blocks skipped);
//! SRT (`hh:mm:ss,mmm` with index lines) is a simple fallback. Cue count and
//! text length are bounded so a hostile or broken file cannot grow the cache
//! or a drawn label without limit.

use std::ops::Range;
use std::path::{Path, PathBuf};

use lmdv_render::{SubtitleAlign, SubtitleCue, SubtitleSpan, SubtitleStyle, SubtitleTrack};

use super::resolve_local_src;

/// The largest subtitle file read from disk: 2 MiB.
pub(crate) const MAX_SUBTITLE_BYTES: u64 = 2 * 1024 * 1024;
/// The most cues kept from one track.
pub(crate) const MAX_CUES: usize = 4096;
/// The most bytes kept from one cue's cleaned text.
pub(crate) const MAX_CUE_TEXT_BYTES: usize = 512;
/// The most simultaneous cues joined at one playback time.
pub(crate) const MAX_ACTIVE_CUES: usize = 8;
/// The most bytes returned for all active cues at one playback time.
pub(crate) const MAX_ACTIVE_TEXT_BYTES: usize = 2048;

/// One parsed subtitle cue with its half-open `[start, end)` time range,
/// inline styles and WebVTT placement settings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cue {
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) text: String,
    pub(crate) spans: Vec<SubtitleSpan>,
    pub(crate) align: SubtitleAlign,
    pub(crate) line_percent: Option<f32>,
    pub(crate) position_percent: Option<f32>,
    pub(crate) size_percent: Option<f32>,
}

/// Cue placement settings parsed from the timing line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CueSettings {
    align: SubtitleAlign,
    line_percent: Option<f32>,
    position_percent: Option<f32>,
    size_percent: Option<f32>,
}

impl Default for CueSettings {
    fn default() -> Self {
        Self { align: SubtitleAlign::Center, line_percent: None, position_percent: None, size_percent: None }
    }
}

/// One parsed local subtitle or caption track.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ParsedTrack {
    pub(crate) cues: Vec<Cue>,
}

impl ParsedTrack {
    /// The active styled cues at `time`, in source order, bounded by
    /// [`MAX_ACTIVE_CUES`] and [`MAX_ACTIVE_TEXT_BYTES`].
    pub(crate) fn active_cues(&self, time: f64) -> Vec<SubtitleCue> {
        if !time.is_finite() {
            return Vec::new();
        }
        let mut out: Vec<SubtitleCue> = Vec::new();
        let mut total = 0usize;
        for cue in &self.cues {
            if !(cue.start <= time && time < cue.end) {
                continue;
            }
            if out.len() >= MAX_ACTIVE_CUES {
                break;
            }
            let separator = usize::from(!out.is_empty());
            if total + separator >= MAX_ACTIVE_TEXT_BYTES {
                break;
            }
            let budget = MAX_ACTIVE_TEXT_BYTES - total - separator;
            let mut end = cue.text.len().min(budget);
            while end > 0 && !cue.text.is_char_boundary(end) {
                end -= 1;
            }
            if end == 0 {
                continue;
            }
            total += separator + end;
            let spans = cue
                .spans
                .iter()
                .filter_map(|span| {
                    let start = span.range.start.min(end);
                    let stop = span.range.end.min(end);
                    (start < stop).then_some(SubtitleSpan { range: start..stop, style: span.style })
                })
                .collect();
            out.push(SubtitleCue {
                text: cue.text[..end].to_owned(),
                spans,
                align: cue.align,
                line_percent: cue.line_percent,
                position_percent: cue.position_percent,
                size_percent: cue.size_percent,
            });
        }
        out
    }

    /// The non-empty cue texts active at `time`, in source order.
    #[cfg(test)]
    pub(crate) fn active_lines(&self, time: f64) -> Vec<String> {
        self.active_cues(time).into_iter().map(|cue| cue.text).collect()
    }
}

/// Resolves one subtitle/caption track to a local path under `base`.
///
/// Tracks whose kind is not absent/`subtitles`/`captions` and non-local sources
/// (schemes, absolute paths, `..` escapes) answer `None`.
pub(crate) fn resolve_track(base: &Path, track: &SubtitleTrack) -> Option<PathBuf> {
    if !is_subtitle_kind(&track.kind) {
        return None;
    }
    resolve_local_src(base, &track.src)
}

/// Whether a `<track kind>` is a subtitle or caption track (an absent kind is
/// subtitles per HTML).
pub(crate) fn is_subtitle_kind(kind: &str) -> bool {
    let kind = kind.trim();
    kind.is_empty() || kind.eq_ignore_ascii_case("subtitles") || kind.eq_ignore_ascii_case("captions")
}

/// Reads and parses one already-resolved local track on a worker thread.
///
/// The path was confined to the document folder by [`resolve_local_src`];
/// [`PathPolicy`] re-checks the canonical target, symlinks, device/network
/// spellings and the 2 MiB cap before reading. Missing, unreadable, oversized
/// or invalid files answer `None` so they are ignored silently by the caller.
pub(crate) fn read_and_parse(base: &Path, path: &Path) -> Option<ParsedTrack> {
    let mut policy = lmdv_io::PathPolicy::new(base);
    policy.max_bytes = MAX_SUBTITLE_BYTES;
    let (_, bytes) = policy.read_asset(path).ok()?;
    if bytes.len() as u64 > MAX_SUBTITLE_BYTES {
        return None;
    }
    parse_subtitles(&bytes)
}

/// Parses a WebVTT or SRT file from bytes.
///
/// A WebVTT file must start with a `WEBVTT` header line; otherwise the text is
/// tried as SRT. Invalid lines and blocks are skipped; a file with no usable
/// cues answers `None` (except a valid empty WebVTT header, which is a valid
/// empty track).
pub(crate) fn parse_subtitles(bytes: &[u8]) -> Option<ParsedTrack> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized = if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.to_owned() };
    let lines: Vec<&str> = normalized.split('\n').collect();
    let first = lines.first().copied().unwrap_or("");
    if has_webvtt_header(first) {
        let mut cues = Vec::new();
        let start = skip_webvtt_header(&lines);
        parse_blocks(&lines[start..], true, &mut cues);
        Some(ParsedTrack { cues })
    } else {
        let mut cues = Vec::new();
        parse_blocks(&lines, false, &mut cues);
        (!cues.is_empty()).then_some(ParsedTrack { cues })
    }
}

fn has_webvtt_header(line: &str) -> bool {
    match line.strip_prefix("WEBVTT") {
        Some("") => true,
        Some(rest) => rest.starts_with([' ', '\t']),
        None => false,
    }
}

/// Skips the `WEBVTT` line and its optional header metadata lines up to the
/// first blank line. A timing line without a blank separator is not skipped.
fn skip_webvtt_header(lines: &[&str]) -> usize {
    let mut index = 1;
    while index < lines.len() {
        let line = lines[index];
        if line.trim().is_empty() {
            index += 1;
            break;
        }
        if line.contains("-->") {
            break;
        }
        index += 1;
    }
    index
}

fn parse_blocks(lines: &[&str], webvtt: bool, cues: &mut Vec<Cue>) {
    let mut block: Vec<&str> = Vec::new();
    for &line in lines {
        if cues.len() >= MAX_CUES {
            return;
        }
        if line.trim().is_empty() {
            process_block(&block, webvtt, cues);
            block.clear();
        } else {
            block.push(line);
        }
    }
    if cues.len() < MAX_CUES {
        process_block(&block, webvtt, cues);
    }
}

fn process_block(block: &[&str], webvtt: bool, cues: &mut Vec<Cue>) {
    if block.is_empty() || cues.len() >= MAX_CUES {
        return;
    }
    let timing_index = if webvtt {
        let first = block[0].trim();
        let keyword = first.split_whitespace().next().unwrap_or("");
        if keyword == "NOTE" || first == "STYLE" || first == "REGION" {
            return;
        }
        if block[0].contains("-->") {
            Some(0)
        } else if block.len() >= 2 && block[1].contains("-->") {
            Some(1)
        } else {
            None
        }
    } else {
        let Some(index) = block.iter().position(|line| line.contains("-->")) else {
            return;
        };
        let comma_timing = block[index].split_once("-->").is_some_and(|(left, right)| {
            left.contains(',') || right.split_whitespace().next().is_some_and(|token| token.contains(','))
        });
        let numeric_index = index > 0
            && !block[index - 1].trim().is_empty()
            && block[index - 1].trim().bytes().all(|byte| byte.is_ascii_digit());
        if !comma_timing && !numeric_index {
            return;
        }
        Some(index)
    };
    let Some(timing_index) = timing_index else {
        return;
    };
    let Some((start, end, settings)) = parse_timing_line(block[timing_index]) else {
        return;
    };
    let (text, spans) = clean_cue_lines(&block[timing_index + 1..]);
    if text.is_empty() {
        return;
    }
    cues.push(Cue {
        start,
        end,
        text,
        spans,
        align: settings.align,
        line_percent: settings.line_percent,
        position_percent: settings.position_percent,
        size_percent: settings.size_percent,
    });
}

fn parse_timing_line(line: &str) -> Option<(f64, f64, CueSettings)> {
    let (left, right) = line.split_once("-->")?;
    let start = parse_timestamp(left.trim())?;
    let mut tokens = right.split_whitespace();
    let end = parse_timestamp(tokens.next()?)?;
    if end <= start {
        return None;
    }
    let mut settings = CueSettings::default();
    for token in tokens {
        let Some((key, value)) = token.split_once(':') else { continue };
        match key.to_ascii_lowercase().as_str() {
            "align" => settings.align = parse_align(value),
            "line" => settings.line_percent = parse_line_setting(value),
            "position" => settings.position_percent = parse_percent_setting(value),
            "size" => settings.size_percent = parse_percent_setting(value),
            _ => {}
        }
    }
    Some((start, end, settings))
}

fn parse_align(value: &str) -> SubtitleAlign {
    match value.trim().to_ascii_lowercase().as_str() {
        "start" | "left" => SubtitleAlign::Left,
        "end" | "right" => SubtitleAlign::Right,
        _ => SubtitleAlign::Center,
    }
}

fn parse_percent_setting(value: &str) -> Option<f32> {
    let raw = value.trim();
    let number = raw.strip_suffix('%').unwrap_or(raw).parse::<f32>().ok()?;
    number.is_finite().then(|| number.clamp(0.0, 100.0))
}

fn parse_line_setting(value: &str) -> Option<f32> {
    let raw = value.trim();
    match raw.to_ascii_lowercase().as_str() {
        "top" => return Some(0.0),
        "middle" => return Some(50.0),
        "bottom" => return Some(100.0),
        _ => {}
    }
    let number = raw.strip_suffix('%').unwrap_or(raw).parse::<f32>().ok().filter(|number| number.is_finite())?;
    let percent = if raw.ends_with('%') {
        number
    } else if number < 0.0 {
        100.0 + number * 5.0
    } else {
        number * 5.0
    };
    Some(percent.clamp(0.0, 100.0))
}

fn parse_timestamp(token: &str) -> Option<f64> {
    let (clock, fraction) = token.rsplit_once(['.', ','])?;
    if fraction.len() != 3 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let millis: u64 = fraction.parse().ok()?;
    let parts: Vec<&str> = clock.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [minutes, seconds] => (0u64, parse_u64(minutes)?, parse_u64(seconds)?),
        [hours, minutes, seconds] => (parse_u64(hours)?, parse_u64(minutes)?, parse_u64(seconds)?),
        _ => return None,
    };
    if minutes >= 60 || seconds >= 60 {
        return None;
    }
    let total = hours as f64 * 3600.0 + minutes as f64 * 60.0 + seconds as f64 + millis as f64 / 1000.0;
    total.is_finite().then_some(total)
}

fn parse_u64(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

/// Cleans and joins the cue's text lines, preserving inline `<b>`/`<i>`/`<u>`
/// styles and entity-decoded byte ranges.
fn clean_cue_lines(lines: &[&str]) -> (String, Vec<SubtitleSpan>) {
    let mut text = String::new();
    let mut spans: Vec<SubtitleSpan> = Vec::new();
    for line in lines {
        let (cleaned, line_spans) = clean_cue_line(line);
        if cleaned.is_empty() {
            continue;
        }
        if !text.is_empty() {
            if MAX_CUE_TEXT_BYTES - text.len() <= 1 {
                break;
            }
            text.push('\n');
        }
        let remaining = MAX_CUE_TEXT_BYTES - text.len();
        if remaining == 0 {
            break;
        }
        let mut end = cleaned.len().min(remaining);
        while end > 0 && !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        if end == 0 {
            break;
        }
        let offset = text.len();
        text.push_str(&cleaned[..end]);
        for span in line_spans {
            let start = span.range.start.min(end);
            let stop = span.range.end.min(end);
            if start < stop {
                push_style_span(&mut spans, offset + start..offset + stop, span.style);
            }
        }
        if text.len() >= MAX_CUE_TEXT_BYTES {
            break;
        }
    }
    (text, spans)
}

fn clean_cue_line(raw: &str) -> (String, Vec<SubtitleSpan>) {
    let mut out = String::new();
    let mut spans: Vec<SubtitleSpan> = Vec::new();
    let mut rest = raw.trim();
    let (mut bold, mut italic, mut underline) = (0usize, 0usize, 0usize);
    while !rest.is_empty() && out.len() < MAX_CUE_TEXT_BYTES {
        if let Some(after) = rest.strip_prefix('<')
            && let Some(close) = after.find('>')
        {
            apply_cue_tag(&after[..close], &mut bold, &mut italic, &mut underline);
            rest = &after[close + 1..];
            continue;
        }
        if rest.starts_with('&')
            && let Some((ch, used)) = decode_entity_at(rest)
        {
            let mut buffer = [0u8; 4];
            let piece = ch.encode_utf8(&mut buffer);
            let remaining = MAX_CUE_TEXT_BYTES - out.len();
            if remaining == 0 {
                break;
            }
            let end = piece.len().min(remaining);
            if end == 0 {
                break;
            }
            let start = out.len();
            let stop = start + end;
            out.push_str(&piece[..end]);
            for (active, style) in
                [(bold, SubtitleStyle::Bold), (italic, SubtitleStyle::Italic), (underline, SubtitleStyle::Underline)]
            {
                if active > 0 {
                    push_style_span(&mut spans, start..stop, style);
                }
            }
            rest = &rest[used..];
            continue;
        }
        let first_len = rest.chars().next().map(char::len_utf8).unwrap_or(rest.len());
        let next = rest[first_len..].find(['<', '&']).map_or(rest.len(), |at| first_len + at);
        let chunk = &rest[..next];
        let remaining = MAX_CUE_TEXT_BYTES - out.len();
        let mut end = chunk.len().min(remaining);
        while end > 0 && !chunk.is_char_boundary(end) {
            end -= 1;
        }
        if end > 0 {
            let start = out.len();
            let stop = start + end;
            out.push_str(&chunk[..end]);
            for (active, style) in
                [(bold, SubtitleStyle::Bold), (italic, SubtitleStyle::Italic), (underline, SubtitleStyle::Underline)]
            {
                if active > 0 {
                    push_style_span(&mut spans, start..stop, style);
                }
            }
        }
        if end < chunk.len() || out.len() >= MAX_CUE_TEXT_BYTES {
            break;
        }
        rest = &rest[next..];
    }
    (out, spans)
}

fn apply_cue_tag(tag: &str, bold: &mut usize, italic: &mut usize, underline: &mut usize) {
    let tag = tag.trim();
    let closing = tag.starts_with('/');
    let name = tag.trim_start_matches('/').split_whitespace().next().unwrap_or("").trim_end_matches('/');
    let lower = name.to_ascii_lowercase();
    let counter = match lower.as_str() {
        "b" | "strong" => Some(bold),
        "i" | "em" => Some(italic),
        "u" => Some(underline),
        _ => None,
    };
    let Some(counter) = counter else { return };
    if closing {
        *counter = counter.saturating_sub(1);
    } else {
        *counter += 1;
    }
}

fn decode_entity_at(input: &str) -> Option<(char, usize)> {
    let after = input.strip_prefix('&')?;
    let semi = after.find(';')?;
    if semi == 0 || semi > 16 {
        return None;
    }
    let ch = decode_entity(&after[..semi])?;
    Some((ch, semi + 2))
}

fn push_style_span(spans: &mut Vec<SubtitleSpan>, range: Range<usize>, style: SubtitleStyle) {
    if range.start >= range.end {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.style == style
        && last.range.end == range.start
    {
        last.range.end = range.end;
        return;
    }
    spans.push(SubtitleSpan { range, style });
}

fn decode_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some('\u{a0}'),
        "copy" => Some('\u{a9}'),
        "reg" => Some('\u{ae}'),
        "trade" => Some('\u{2122}'),
        "mdash" => Some('\u{2014}'),
        "ndash" => Some('\u{2013}'),
        "hellip" => Some('\u{2026}'),
        "laquo" => Some('\u{ab}'),
        "raquo" => Some('\u{bb}'),
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            char::from_u32(u32::from_str_radix(&entity[2..], 16).ok()?)
        }
        _ if entity.starts_with('#') => char::from_u32(entity[1..].parse::<u32>().ok()?),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(track: &ParsedTrack) -> Vec<&str> {
        track.cues.iter().map(|cue| cue.text.as_str()).collect()
    }

    #[test]
    fn webvtt_parses_timestamps_settings_multiline_tags_and_entities() {
        let source = "WEBVTT - demo\r\n\r\nNOTE ignored\r\ncomment line\r\n\r\nSTYLE\r\n::cue { color: red }\r\n\r\nREGION\r\nid:r1\r\n\r\ncue-1\r\n00:00:01.500 --> 00:00:03.000 align:start position:10%\r\n<b>Hello</b> &amp; <i>welcome</i>\r\nsecond &lt;line&gt;\r\n\r\n00:04.250 --> 00:05.500\r\nNo cue id\r\n";
        let track = parse_subtitles(source.as_bytes()).expect("a WebVTT track");
        assert_eq!(track.cues.len(), 2);
        assert_eq!(track.cues[0].start, 1.5);
        assert_eq!(track.cues[0].end, 3.0);
        assert_eq!(track.cues[0].text, "Hello & welcome\nsecond <line>");
        assert_eq!(track.cues[1].start, 4.25);
        assert_eq!(track.cues[1].end, 5.5);
        assert_eq!(track.cues[1].text, "No cue id");
    }

    #[test]
    fn srt_fallback_parses_indexed_comma_timings_and_multiline_text() {
        let source = "1\r\n00:00:00,500 --> 00:00:02,000 X1:0\r\n<i>First</i> line\r\nSecond &amp; line\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,250\r\nThird\r\n";
        let track = parse_subtitles(source.as_bytes()).expect("an SRT track");
        assert_eq!(track.cues.len(), 2);
        assert_eq!(track.cues[0].start, 0.5);
        assert_eq!(track.cues[0].end, 2.0);
        assert_eq!(track.cues[0].text, "First line\nSecond & line");
        assert_eq!(track.cues[1].start, 3.0);
        assert_eq!(track.cues[1].end, 4.25);
        assert_eq!(track.cues[1].text, "Third");
    }

    #[test]
    fn invalid_header_timings_and_lines_are_ignored() {
        assert!(parse_subtitles(b"not a subtitle file").is_none());
        assert!(parse_subtitles(b"00:00:01.000 --> 00:00:02.000\nmissing header\n").is_none());
        assert!(
            parse_subtitles(
                b"WEBVTT\n\n00:00:xx.000 --> 00:00:02.000\nbad start\n\n00:00:01.000 --> 00:00:02.000\nvalid\n"
            )
            .is_some_and(|track| texts(&track) == ["valid"])
        );
        assert!(
            parse_subtitles(b"WEBVTT\n\n00:00:02.000 --> 00:00:01.000\nbackwards\n")
                .is_some_and(|track| track.cues.is_empty())
        );
        assert!(
            parse_subtitles(b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\n").is_some_and(|track| track.cues.is_empty())
        );
        assert!(parse_subtitles(b"\xff\xfe").is_none());
    }

    #[test]
    fn active_cues_use_half_open_boundaries_and_preserve_cue_order() {
        let track = parse_subtitles(
            b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nfirst\n\n00:00:01.000 --> 00:00:02.000\nsecond\n\n00:00:02.000 --> 00:00:03.000\nthird\n",
        )
        .expect("a track");
        assert!(track.active_lines(0.999).is_empty());
        assert_eq!(track.active_lines(1.0), ["first", "second"]);
        assert_eq!(track.active_lines(1.5), ["first", "second"]);
        assert_eq!(track.active_lines(2.0), ["third"]);
        assert_eq!(track.active_lines(3.0), Vec::<String>::new());
        assert!(track.active_lines(f64::NAN).is_empty());
    }

    #[test]
    fn cue_count_text_length_and_active_output_are_bounded() {
        let mut source = String::from("WEBVTT\n\n");
        for index in 0..MAX_CUES + 5 {
            source.push_str(&format!("00:00:01.000 --> 00:00:02.000\nline {index}\n\n"));
        }
        let track = parse_subtitles(source.as_bytes()).expect("capped track");
        assert_eq!(track.cues.len(), MAX_CUES);

        let huge = "x".repeat(MAX_CUE_TEXT_BYTES * 3);
        let long = parse_subtitles(format!("WEBVTT\n\n00:00:01.000 --> 00:00:09.000\n{huge}\n").as_bytes())
            .expect("a long cue");
        assert_eq!(long.cues.len(), 1);
        assert_eq!(long.cues[0].text.len(), MAX_CUE_TEXT_BYTES);

        let mut active = String::from("WEBVTT\n\n");
        for index in 0..MAX_ACTIVE_CUES + 4 {
            active.push_str("00:00:01.000 --> 00:00:02.000\n");
            active.push_str(&format!("{index}"));
            active.push_str(&"y".repeat(MAX_CUE_TEXT_BYTES - 2));
            active.push_str("\n\n");
        }
        let active = parse_subtitles(active.as_bytes()).expect("active track");
        let lines = active.active_lines(1.5);
        assert!(lines.len() <= MAX_ACTIVE_CUES);
        let total = lines.iter().map(String::len).sum::<usize>() + lines.len().saturating_sub(1);
        assert!(total <= MAX_ACTIVE_TEXT_BYTES, "active output stays bounded: {total}");
    }

    #[test]
    fn entities_decode_named_and_numeric_forms_and_tags_strip() {
        let track = parse_subtitles(
            b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\n<v Speaker><u>A</u> &quot;B&quot; &#39;C&#39; &#x3C;tag</v>\n",
        )
        .expect("a track");
        assert_eq!(track.cues[0].text, "A \"B\" 'C' <tag");
        assert_eq!(track.cues[0].spans, vec![SubtitleSpan { range: 0..1, style: SubtitleStyle::Underline }]);
    }

    #[test]
    fn webvtt_inline_styles_and_cue_settings_are_preserved() {
        let source = concat!(
            "WEBVTT\n\n",
            "00:00:01.000 --> 00:00:03.000 align:start line:80% position:10% size:60%\n",
            "<b>Bold</b> <i>it</i> <u>under</u>\n",
        );
        let track = parse_subtitles(source.as_bytes()).expect("a styled track");
        let cue = &track.cues[0];
        assert_eq!(cue.text, "Bold it under");
        assert_eq!(cue.align, SubtitleAlign::Left);
        assert_eq!(cue.line_percent, Some(80.0));
        assert_eq!(cue.position_percent, Some(10.0));
        assert_eq!(cue.size_percent, Some(60.0));
        assert_eq!(
            cue.spans,
            vec![
                SubtitleSpan { range: 0..4, style: SubtitleStyle::Bold },
                SubtitleSpan { range: 5..7, style: SubtitleStyle::Italic },
                SubtitleSpan { range: 8..13, style: SubtitleStyle::Underline },
            ]
        );
        let active = track.active_cues(2.0);
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].text, "Bold it under");
        assert_eq!(active[0].align, SubtitleAlign::Left);
        assert_eq!(active[0].line_percent, Some(80.0));
        assert_eq!(active[0].position_percent, Some(10.0));
        assert_eq!(active[0].size_percent, Some(60.0));
        assert_eq!(active[0].spans, cue.spans);
    }

    #[test]
    fn nested_cue_styles_and_line_keywords_parse() {
        let source = "WEBVTT\n\n00:00:01.000 --> 00:00:02.000 align:end line:top\n<b>bold <i>both</i></b>\n";
        let track = parse_subtitles(source.as_bytes()).expect("a nested track");
        let cue = &track.cues[0];
        assert_eq!(cue.text, "bold both");
        assert_eq!(cue.align, SubtitleAlign::Right);
        assert_eq!(cue.line_percent, Some(0.0));
        assert_eq!(
            cue.spans,
            vec![
                SubtitleSpan { range: 0..9, style: SubtitleStyle::Bold },
                SubtitleSpan { range: 5..9, style: SubtitleStyle::Italic },
            ]
        );
        let srt = parse_subtitles(b"1\n00:00:01,000 --> 00:00:02,000\n<i>First</i> line\n").expect("srt");
        assert_eq!(srt.cues[0].text, "First line");
        assert_eq!(srt.cues[0].spans, vec![SubtitleSpan { range: 0..5, style: SubtitleStyle::Italic }]);
    }
}
