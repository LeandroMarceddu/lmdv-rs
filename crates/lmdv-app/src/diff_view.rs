//! Pure side-by-side line diff for comparing two open documents (OI-212).
//!
//! This module knows nothing about tabs, paths, jobs, Rune, i18n or the UI: the
//! caller hands it the two source strings and decides what to draw. Both text
//! bytes and line numbers are preserved verbatim apart from CRLF normalization,
//! so the orchestrator's view can map a row back to a document line.
//!
//! Lines are split on LF. A trailing `\r` on each split line is removed, which
//! folds CRLF into LF without touching a lone carriage return inside a line.
//! A trailing LF does not create a final empty line — it only terminates the
//! last one — while interior blank lines (and a document that is a single LF)
//! keep their empty line. An entirely empty string has no lines.
//!
//! Up to [`MAX_LINES`] lines on each side, the result is a deterministic
//! longest-common-subsequence diff: when a step could be a removal or an
//! addition with the same LCS value, the addition wins in the backward pass,
//! so the forward sequence shows `Removed` before `Added` within a change.
//! Beyond the cap the quadratic table is not built; instead a common prefix
//! and a common suffix are kept verbatim and the unmatched middle is replaced
//! by a single marker line. That marker is a `Same` line so [`rows`] shows it
//! on both sides; because it is not a real source line, line numbers past it
//! are only approximate.

use DiffLine::{Added, Removed, Same};

/// One line of a sequential diff: unchanged in both, added in `new`, or removed
/// from `old`. The string is the line's text with no line terminator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffLine {
    Same(String),
    Added(String),
    Removed(String),
}

/// One row of a side-by-side diff.
///
/// `left`/`right` are 0-based indices into the split line arrays of `old` and
/// `new` respectively; the caller can add one for a human line number. A
/// missing side (`None`) is a gap, and its text is `None` too. A `Removed` and
/// an `Added` line from the same change are placed in the same row where
/// possible, with extra removals or additions getting rows with a gap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRow {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub left_line: Option<String>,
    pub right_line: Option<String>,
}

/// Largest number of lines per side for which the full LCS table is built.
/// One line over this on either side switches to the bounded prefix/suffix
/// path, keeping the work linear rather than O(n*m).
const MAX_LINES: usize = 2_000;

/// The single line that stands in for an uncomputed middle region over the cap.
/// Crate-visible so the tests can assert the exact string without a copy.
pub(crate) const TRUNCATED_MARKER: &str = "... diff truncated (over 2000 lines) ...";

/// A deterministic LCS line diff of `old` and `new`.
///
/// See the module docs for line splitting, CRLF handling and the cap.
pub fn diff(old: &str, new: &str) -> Vec<DiffLine> {
    let before = split_lines(old);
    let after = split_lines(new);
    if before.len() > MAX_LINES || after.len() > MAX_LINES {
        capped_diff(&before, &after)
    } else {
        lcs_diff(&before, &after)
    }
}

/// The sequential diff from [`diff`] laid out for two columns.
///
/// Each `Same` line becomes a row present on both sides. A maximal run of
/// consecutive `Removed`/`Added` lines becomes one change: removals are listed
/// on the left, additions on the right, paired by position, and the longer
/// side's leftovers get rows with a gap. Line numbers are 0-based indices into
/// the two split line arrays.
pub fn rows(old: &str, new: &str) -> Vec<DiffRow> {
    let lines = diff(old, new);
    let mut out = Vec::new();
    let mut left = 0usize;
    let mut right = 0usize;
    let mut at = 0usize;

    while at < lines.len() {
        match &lines[at] {
            Same(text) => {
                out.push(DiffRow {
                    left: Some(left),
                    right: Some(right),
                    left_line: Some(text.clone()),
                    right_line: Some(text.clone()),
                });
                left += 1;
                right += 1;
                at += 1;
            }
            Removed(_) | Added(_) => {
                let mut removed = Vec::new();
                let mut added = Vec::new();
                while at < lines.len() {
                    match &lines[at] {
                        Removed(text) => {
                            removed.push(text.clone());
                            at += 1;
                        }
                        Added(text) => {
                            added.push(text.clone());
                            at += 1;
                        }
                        Same(_) => break,
                    }
                }
                for index in 0..removed.len().max(added.len()) {
                    out.push(DiffRow {
                        left: removed.get(index).map(|_| left + index),
                        right: added.get(index).map(|_| right + index),
                        left_line: removed.get(index).cloned(),
                        right_line: added.get(index).cloned(),
                    });
                }
                left += removed.len();
                right += added.len();
            }
        }
    }
    out
}

/// Splits `text` into terminator-free lines, normalizing CRLF.
fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> =
        text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned()).collect();
    if text.ends_with('\n') {
        // The split's final empty element is the LF's artifact, not a line.
        lines.pop();
    }
    lines
}

/// The exact LCS diff, used at or below the cap.
fn lcs_diff(before: &[String], after: &[String]) -> Vec<DiffLine> {
    let n = before.len();
    let m = after.len();
    let width = m + 1;
    // dp[i][j] is the LCS length of before[..i] and after[..j]. u32 is ample:
    // the maximum here is MAX_LINES.
    let mut dp = vec![0u32; (n + 1) * width];
    for i in 1..=n {
        let row = i * width;
        let previous = (i - 1) * width;
        for j in 1..=m {
            dp[row + j] = if before[i - 1] == after[j - 1] {
                dp[previous + j - 1] + 1
            } else {
                dp[previous + j].max(dp[row + j - 1])
            };
        }
    }

    let mut out = Vec::new();
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        if before[i - 1] == after[j - 1] {
            out.push(Same(before[i - 1].clone()));
            i -= 1;
            j -= 1;
        } else if dp[i * width + (j - 1)] >= dp[(i - 1) * width + j] {
            // On a tie prefer the addition in this backward pass, which puts
            // removals before additions in the reversed, forward result.
            out.push(Added(after[j - 1].clone()));
            j -= 1;
        } else {
            out.push(Removed(before[i - 1].clone()));
            i -= 1;
        }
    }
    while i > 0 {
        out.push(Removed(before[i - 1].clone()));
        i -= 1;
    }
    while j > 0 {
        out.push(Added(after[j - 1].clone()));
        j -= 1;
    }
    out.reverse();
    out
}

/// The bounded diff: common prefix, marker, common suffix. No O(n*m) table.
fn capped_diff(before: &[String], after: &[String]) -> Vec<DiffLine> {
    let limit = before.len().min(after.len());
    let mut prefix = 0usize;
    while prefix < limit && before[prefix] == after[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < limit - prefix && before[before.len() - 1 - suffix] == after[after.len() - 1 - suffix] {
        suffix += 1;
    }

    let mut out = Vec::with_capacity(prefix + 1 + suffix);
    for line in &before[..prefix] {
        out.push(Same(line.clone()));
    }
    out.push(Same(TRUNCATED_MARKER.to_owned()));
    for line in &before[before.len() - suffix..] {
        out.push(Same(line.clone()));
    }
    out
}
