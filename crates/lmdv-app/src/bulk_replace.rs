//! OI-249: bulk find and replace across the browser's folder root.
//!
//! The reviewer sees everything before anything is written. Matching delegates
//! to [`lmdv_edit::find`] (literal, whole-word, regex and Unicode case folding
//! are exactly the editor find bar's), and a replacement keeps the case style
//! of the text it replaces (`Foo` → `Bar`, `FOO` → `BAR`, `foo` → `bar`).
//!
//! * [`rewrite`] is pure: text in, rewritten text and per-match previews out.
//! * [`scan_folder`] is the worker-side preview read: the same bounded tree
//!   walk as the file browser (`list_tree_capped`: depth 4, 4,000 files,
//!   hidden/build folders skipped), plus an `assets`/build filter, an 8 MiB
//!   per-file byte cap, a 64 MiB total byte cap and a 20,000 match cap. It only
//!   reads. The browser listing keeps its own 2,000-file cap; bulk replace
//!   uses the higher cap because a folder-wide replace is a deliberate bulk
//!   action.
//! * [`write_targets`] is the worker-side Replace all: every file is re-read,
//!   checked against the metadata *and* text hash captured by the preview,
//!   and saved through [`lmdv_io::save_document`] with the file's own EOL and
//!   the normal conflict check. A dirty open file is skipped before it is
//!   touched. Every target returns one outcome; nothing fails silently.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use lmdv_core::{Eol, FileMeta};
use lmdv_edit::{FindOptions, expand_replacement, find_error, matches_in};

/// The default per-file preview/read limit (8 MiB). Larger files are skipped
/// and counted instead of loading the whole folder into memory.
pub const MAX_BULK_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// The default total bytes one preview scan reads (64 MiB).
pub const MAX_BULK_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
/// The default file cap for one folder-wide preview scan (4,000). The walk
/// uses [`lmdv_io::tree::list_tree_capped`] so the browser's 2,000-file
/// listing limit does not bound bulk replace.
pub const MAX_BULK_FILES: usize = 4_000;
/// The default match cap for one preview (20,000); reaching it marks the
/// preview incomplete so Replace all refuses rather than writing a partial
/// preview.
pub const MAX_BULK_MATCHES: usize = 20_000;
/// The deepest relative path a scan accepts, in components, matching the
/// browser tree's [`lmdv_io::tree::MAX_TREE_DEPTH`].
pub const MAX_BULK_DEPTH: usize = lmdv_io::tree::MAX_TREE_DEPTH;
/// The most characters a single old/new line snippet shows, ellipses included.
pub const BULK_SNIPPET_CHARS: usize = 160;
/// Extra folder names skipped beyond the browser tree's system/build list.
pub const BULK_SKIP_FOLDERS: [&str; 5] = ["assets", "build", "out", "_build", "coverage"];

/// Limits for one preview scan. Tests shrink these to prove the scan is
/// bounded; production uses [`Default`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BulkLimits {
    pub max_depth: usize,
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_matches: usize,
}

impl Default for BulkLimits {
    fn default() -> Self {
        Self {
            max_depth: MAX_BULK_DEPTH,
            max_files: MAX_BULK_FILES,
            max_file_bytes: MAX_BULK_FILE_BYTES,
            max_total_bytes: MAX_BULK_TOTAL_BYTES,
            max_matches: MAX_BULK_MATCHES,
        }
    }
}

/// One match in a file, with its 1-based line and the old/new line snippets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BulkMatch {
    /// 1-based line of the match in the original text.
    pub line: usize,
    /// The matched text itself.
    pub old: String,
    /// The original line, windowed around the match.
    pub old_snippet: String,
    /// The rewritten line, windowed around the replacement.
    pub new_snippet: String,
    /// Byte range in the original LF text.
    pub range: Range<usize>,
}

/// The pure result of applying one find/replace to text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewrite {
    /// The LF text after every replacement.
    pub text: String,
    /// One entry per match, in source order.
    pub hits: Vec<BulkMatch>,
}

/// One matched file in a preview. No text from the file is written or saved
/// until Replace all; `hash` and `meta` pin the version the preview saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BulkFilePreview {
    pub path: PathBuf,
    /// Path relative to the folder root, with `/` separators.
    pub relative: String,
    /// Metadata of the file the preview read.
    pub meta: FileMeta,
    /// BLAKE3 of the LF text the preview saw.
    pub hash: [u8; 32],
    /// The file's own line ending, applied on write.
    pub eol: Eol,
    /// Whether the scanned file began with a UTF-8 BOM (never re-added on save).
    pub had_bom: bool,
    /// Every match in this file.
    pub matches: Vec<BulkMatch>,
}

/// A complete read-only preview of one query/replacement in a folder root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BulkPreview {
    pub root: PathBuf,
    pub query: String,
    pub replacement: String,
    pub options: FindOptions,
    /// Files with matches, sorted by relative path.
    pub files: Vec<BulkFilePreview>,
    /// Markdown files read (with or without matches).
    pub scanned_files: usize,
    /// Total matches across `files`.
    pub total_matches: usize,
    /// Files skipped because of [`BulkLimits::max_file_bytes`].
    pub skipped_oversize: usize,
    /// A depth, file, byte or match limit stopped the scan early.
    pub truncated: bool,
}

/// The request a preview was built from, kept so Replace all refreshes it.
#[derive(Clone, Debug)]
pub struct BulkRequest {
    pub root: PathBuf,
    pub query: String,
    pub replacement: String,
    pub options: FindOptions,
}

/// One file to write in the Replace all job.
#[derive(Clone, Debug)]
pub struct BulkWriteTarget {
    pub path: PathBuf,
    pub meta: FileMeta,
    pub hash: [u8; 32],
    pub matches: usize,
}

/// Why one target file was not written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulkSkipReason {
    /// The file's metadata or text changed after the preview was taken.
    ChangedSincePreview,
    /// The file was open and dirty in a window when Replace all started.
    DirtyBuffer,
    /// Reading or writing failed for another reason.
    Failed,
}

/// The outcome for one target file. Every target has exactly one outcome.
#[derive(Clone, Debug)]
pub enum BulkWriteOutcome {
    Updated {
        path: PathBuf,
        /// The rewritten LF text that was written (for open buffers).
        text: String,
        /// Metadata after the atomic write.
        meta: FileMeta,
        /// Metadata the preview scanned (identity lookup for open docs).
        old_meta: FileMeta,
        eol: Eol,
        matches: usize,
    },
    Skipped {
        path: PathBuf,
        reason: BulkSkipReason,
        detail: Option<String>,
        matches: usize,
    },
}

/// One skipped file in the UI report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BulkSkippedFile {
    pub path: PathBuf,
    pub reason: BulkSkipReason,
    pub detail: Option<String>,
    pub matches: usize,
}

/// The exact list of files updated and skipped by one Replace all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BulkReport {
    pub updated: Vec<PathBuf>,
    pub updated_matches: usize,
    pub skipped: Vec<BulkSkippedFile>,
}

/// Per-window bulk-replace dialog state. Jobs carry the actual I/O.
#[derive(Clone, Debug, Default)]
pub struct BulkState {
    pub open: bool,
    pub options: FindOptions,
    pub scanning: bool,
    pub writing: bool,
    pub preview_job: Option<lmdv_core::JobId>,
    pub write_job: Option<lmdv_core::JobId>,
    pub preview: Option<BulkPreview>,
    pub request: Option<BulkRequest>,
    pub error: Option<String>,
    pub report: Option<BulkReport>,
    pub root: Option<PathBuf>,
}

/// Makes `replacement` take the case style of `matched`.
///
/// All-uppercase matches uppercase the replacement, lowercase matches
/// lowercase it, and title-case matches capitalise the replacement's first
/// letter and lowercase the rest. Mixed-case matches and letterless
/// replacements are left exactly as typed.
pub fn preserve_case(matched: &str, replacement: &str) -> String {
    if replacement.is_empty() {
        return String::new();
    }
    let letters: Vec<char> = matched.chars().filter(|ch| ch.is_alphabetic()).collect();
    if letters.is_empty() {
        return replacement.to_owned();
    }
    let all_upper = letters.iter().all(|ch| ch.is_uppercase());
    let all_lower = letters.iter().all(|ch| ch.is_lowercase());
    if all_upper {
        return replacement.to_uppercase();
    }
    if all_lower {
        return replacement.to_lowercase();
    }
    let first_upper = letters.first().is_some_and(|ch| ch.is_uppercase());
    let rest_lower = letters.iter().skip(1).all(|ch| ch.is_lowercase());
    if first_upper && rest_lower {
        let mut out = String::with_capacity(replacement.len());
        let mut first = true;
        for ch in replacement.chars() {
            if ch.is_alphabetic() {
                if first {
                    out.extend(ch.to_uppercase());
                    first = false;
                } else {
                    out.extend(ch.to_lowercase());
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    replacement.to_owned()
}

/// Applies a bulk replacement to LF text using the editor find semantics.
///
/// Empty queries and invalid regexes return the text unchanged with no hits;
/// callers validate with [`lmdv_edit::find_error`] before scanning.
pub fn rewrite(text: &str, query: &str, replacement: &str, options: &FindOptions) -> Rewrite {
    if query.is_empty() || find_error(query, options).is_some() {
        return Rewrite { text: text.to_owned(), hits: Vec::new() };
    }
    let found = matches_in(text, query, options);
    if found.is_empty() {
        return Rewrite { text: text.to_owned(), hits: Vec::new() };
    }
    let old_lines = line_starts(text);
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;
    let mut placed: Vec<(Range<usize>, usize, String)> = Vec::with_capacity(found.len());
    for hit in found {
        let range = hit.range;
        let matched = text[range.clone()].to_owned();
        // Regex replacements expand `$1`..`$9`, `$0`, `$&`, `${n}` and `$$`.
        // Literal mode keeps the editor's case-preservation behavior.
        let replacement = if options.regex {
            expand_replacement(replacement, &hit.groups)
        } else {
            preserve_case(&matched, replacement)
        };
        out.push_str(&text[last..range.start]);
        let new_start = out.len();
        out.push_str(&replacement);
        last = range.end;
        placed.push((range, new_start, matched));
    }
    out.push_str(&text[last..]);

    let new_lines = line_starts(&out);
    let hits = placed
        .into_iter()
        .map(|(range, new_start, old)| {
            let old_line = line_at(&old_lines, range.start);
            let (old_start, old_end) = line_bounds(text, &old_lines, old_line);
            let old_snippet = window_line(&text[old_start..old_end], range.start - old_start);
            let new_line = line_at(&new_lines, new_start);
            let (new_start_line, new_end_line) = line_bounds(&out, &new_lines, new_line);
            let focus = new_start.saturating_sub(new_start_line).min(new_end_line.saturating_sub(new_start_line));
            let new_snippet = window_line(&out[new_start_line..new_end_line], focus);
            BulkMatch { line: old_line + 1, old, old_snippet, new_snippet, range }
        })
        .collect();
    Rewrite { text: out, hits }
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

fn line_at(starts: &[usize], byte: usize) -> usize {
    starts.partition_point(|&start| start <= byte).saturating_sub(1)
}

fn line_bounds(text: &str, starts: &[usize], line: usize) -> (usize, usize) {
    let start = starts.get(line).copied().unwrap_or(0).min(text.len());
    let end = starts.get(line + 1).map_or(text.len(), |&next| next.saturating_sub(1)).min(text.len()).max(start);
    (start, end)
}

/// A line trimmed only at its end and windowed around `focus` (a byte offset
/// into `line`) to at most [`BULK_SNIPPET_CHARS`] characters, with ellipses.
fn window_line(line: &str, focus: usize) -> String {
    let line = line.trim_end_matches('\r');
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= BULK_SNIPPET_CHARS {
        return line.to_owned();
    }
    let focus = focus.min(line.len());
    let focus_char = line[..focus].chars().count();
    let lead = focus_char.saturating_sub(60);
    let mut start = lead.min(chars.len().saturating_sub(BULK_SNIPPET_CHARS - 2));
    let mut end = (start + BULK_SNIPPET_CHARS - 2).min(chars.len());
    let lead_dots = start > 0;
    let trail_dots = end < chars.len();
    let budget = BULK_SNIPPET_CHARS - usize::from(lead_dots) - usize::from(trail_dots);
    start = lead.min(chars.len().saturating_sub(budget));
    end = (start + budget).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

fn relative_skipped(relative: &Path, max_depth: usize) -> bool {
    let components: Vec<String> =
        relative.components().filter_map(|part| part.as_os_str().to_str().map(str::to_owned)).collect();
    if components.len() > max_depth {
        return true;
    }
    // Every parent component must be allowed; the file name itself may be a dot
    // Markdown file, as in the browser's own listing.
    for folder in components.iter().take(components.len().saturating_sub(1)) {
        let lower = folder.to_lowercase();
        if lmdv_io::tree::is_skipped_folder(folder) || BULK_SKIP_FOLDERS.iter().any(|known| lower == *known) {
            return true;
        }
    }
    false
}

/// Scans the Markdown files under `root` for matches, without writing anything.
///
/// The walk follows `lmdv_io::tree::list_tree_capped` (bounded depth, a
/// [`MAX_BULK_FILES`] cap, hidden and build/system folders skipped), skips
/// `assets` and extra build folders, caps each file's size (8 MiB by default),
/// the total bytes read (64 MiB) and the total matches (20,000), and returns
/// the files with matches sorted by relative path. A walk cut off by the file
/// cap or limits marks the preview truncated.
pub fn scan_folder(
    root: &Path,
    query: &str,
    replacement: &str,
    options: &FindOptions,
    limits: &BulkLimits,
) -> Result<BulkPreview, String> {
    if let Some(error) = find_error(query, options) {
        return Err(error);
    }
    let (listing, listing_truncated) =
        lmdv_io::tree::list_tree_capped(root, MAX_BULK_FILES).map_err(|error| error.to_string())?;
    let mut preview = BulkPreview {
        root: listing.root.clone(),
        query: query.to_owned(),
        replacement: replacement.to_owned(),
        options: *options,
        files: Vec::new(),
        scanned_files: 0,
        total_matches: 0,
        skipped_oversize: 0,
        truncated: false,
    };
    if query.is_empty() {
        return Ok(preview);
    }
    preview.truncated = listing_truncated;
    let mut total_bytes = 0u64;
    for entry in listing.files() {
        let relative = entry.path.strip_prefix(&listing.root).unwrap_or(&entry.path);
        if relative_skipped(relative, limits.max_depth) {
            continue;
        }
        if preview.scanned_files >= limits.max_files {
            preview.truncated = true;
            break;
        }
        let meta = match lmdv_io::probe(&entry.path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.len > limits.max_file_bytes {
            preview.skipped_oversize += 1;
            continue;
        }
        if total_bytes.saturating_add(meta.len) > limits.max_total_bytes {
            preview.truncated = true;
            break;
        }
        let loaded = match lmdv_io::read_document(&entry.path) {
            Ok(loaded) => loaded,
            Err(_) => continue,
        };
        preview.scanned_files += 1;
        total_bytes = total_bytes.saturating_add(meta.len);
        let rewrite = rewrite(loaded.buffer.text(), query, replacement, options);
        if rewrite.hits.is_empty() {
            continue;
        }
        if preview.total_matches.saturating_add(rewrite.hits.len()) > limits.max_matches {
            preview.truncated = true;
            break;
        }
        preview.total_matches += rewrite.hits.len();
        preview.files.push(BulkFilePreview {
            path: entry.path.clone(),
            relative: relative.to_string_lossy().replace('\\', "/"),
            meta: loaded.meta,
            hash: lmdv_core::hash_text(loaded.buffer.text()),
            eol: loaded.buffer.eol(),
            had_bom: loaded.buffer.had_bom(),
            matches: rewrite.hits,
        });
    }
    preview.files.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(preview)
}

/// Writes every target through the normal save path, re-reading and checking
/// each file against the preview's metadata and text hash first.
///
/// Dirty paths are skipped without a read or write. A file that changed since
/// the preview (including a deletion) is reported as
/// [`BulkSkipReason::ChangedSincePreview`], never overwritten. Every target
/// gets exactly one outcome; one failure does not stop the rest.
pub fn write_targets(
    query: &str,
    replacement: &str,
    options: &FindOptions,
    targets: &[BulkWriteTarget],
    dirty_paths: &BTreeSet<PathBuf>,
) -> Vec<BulkWriteOutcome> {
    let dirty: BTreeSet<PathBuf> = dirty_paths.iter().map(|path| lmdv_io::absolute_lexical(path)).collect();
    targets
        .iter()
        .map(|target| {
            let path = lmdv_io::absolute_lexical(&target.path);
            if dirty.contains(&path) {
                return BulkWriteOutcome::Skipped {
                    path: target.path.clone(),
                    reason: BulkSkipReason::DirtyBuffer,
                    detail: None,
                    matches: target.matches,
                };
            }
            let loaded = match lmdv_io::read_document(&target.path) {
                Ok(loaded) => loaded,
                Err(lmdv_io::ReadError::NotFound(_)) => {
                    return BulkWriteOutcome::Skipped {
                        path: target.path.clone(),
                        reason: BulkSkipReason::ChangedSincePreview,
                        detail: None,
                        matches: target.matches,
                    };
                }
                Err(error) => {
                    return BulkWriteOutcome::Skipped {
                        path: target.path.clone(),
                        reason: BulkSkipReason::Failed,
                        detail: Some(error.to_string()),
                        matches: target.matches,
                    };
                }
            };
            if !lmdv_io::write::meta_matches(&target.meta, &loaded.meta)
                || lmdv_core::hash_text(loaded.buffer.text()) != target.hash
            {
                return BulkWriteOutcome::Skipped {
                    path: target.path.clone(),
                    reason: BulkSkipReason::ChangedSincePreview,
                    detail: None,
                    matches: target.matches,
                };
            }
            let rewrite = rewrite(loaded.buffer.text(), query, replacement, options);
            if rewrite.hits.is_empty() {
                return BulkWriteOutcome::Skipped {
                    path: target.path.clone(),
                    reason: BulkSkipReason::ChangedSincePreview,
                    detail: None,
                    matches: target.matches,
                };
            }
            let eol = loaded.buffer.eol();
            match lmdv_io::save_document(&target.path, &rewrite.text, eol, Some(target.meta), false) {
                Ok(outcome) => BulkWriteOutcome::Updated {
                    path: outcome.path,
                    text: rewrite.text,
                    meta: outcome.meta,
                    old_meta: target.meta,
                    eol,
                    matches: rewrite.hits.len(),
                },
                Err(lmdv_io::WriteError::Conflict | lmdv_io::WriteError::Deleted(_)) => BulkWriteOutcome::Skipped {
                    path: target.path.clone(),
                    reason: BulkSkipReason::ChangedSincePreview,
                    detail: None,
                    matches: target.matches,
                },
                Err(error) => BulkWriteOutcome::Skipped {
                    path: target.path.clone(),
                    reason: BulkSkipReason::Failed,
                    detail: Some(error.to_string()),
                    matches: target.matches,
                },
            }
        })
        .collect()
}
