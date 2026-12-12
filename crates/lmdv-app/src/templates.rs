//! Pure "New from template" registry (OI-205).
//!
//! The four built-in skeletons live here as data only: no Rune element, no
//! layout, no filesystem I/O and no locale catalog edits. [`Template::label_key`]
//! is an i18n key the orchestrator resolves in the UI; ids stay stable and
//! unlocalized. The Markdown bodies are small skeletons with YAML front matter
//! and headings, with no dates or machine-local data baked in.
//!
//! Wiring `mod templates` / `mod templates_tests` in `lib.rs` and adding the
//! `template.*` keys to the locale catalogs belong to the orchestrator.

/// One built-in document skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    /// Stable id used by [`body`] and by the start-page action. Never localized.
    pub id: &'static str,
    /// i18n key the orchestrator resolves to the template's display label.
    pub label_key: &'static str,
    /// The Markdown skeleton, starting with a `---` front-matter block.
    pub body: &'static str,
}

/// The four built-in templates: blank, meeting notes, journal, project brief.
pub const BUILTIN: &[Template] = &[
    Template { id: "blank", label_key: "template.blank", body: concat!("---\n", "title:\n", "---\n", "\n", "# \n") },
    Template {
        id: "meeting-notes",
        label_key: "template.meeting",
        body: concat!(
            "---\n",
            "title: Meeting notes\n",
            "---\n",
            "\n",
            "# Meeting notes\n",
            "\n",
            "## Attendees\n",
            "\n",
            "-\n",
            "\n",
            "## Agenda\n",
            "\n",
            "-\n",
            "\n",
            "## Notes\n",
            "\n",
            "\n",
            "\n",
            "## Decisions\n",
            "\n",
            "-\n",
            "\n",
            "## Action items\n",
            "\n",
            "- [ ]\n",
        ),
    },
    Template {
        id: "journal",
        label_key: "template.journal",
        body: concat!(
            "---\n",
            "title: Journal\n",
            "---\n",
            "\n",
            "# Journal\n",
            "\n",
            "## Today\n",
            "\n",
            "\n",
            "\n",
            "## Reflections\n",
            "\n",
            "\n",
        ),
    },
    Template {
        id: "project-brief",
        label_key: "template.projectBrief",
        body: concat!(
            "---\n",
            "title: Project brief\n",
            "---\n",
            "\n",
            "# Project brief\n",
            "\n",
            "## Overview\n",
            "\n",
            "\n",
            "\n",
            "## Goals\n",
            "\n",
            "-\n",
            "\n",
            "## Scope\n",
            "\n",
            "\n",
            "\n",
            "## Milestones\n",
            "\n",
            "-\n",
            "\n",
            "## Risks\n",
            "\n",
            "\n",
        ),
    },
];

/// The body of the template with this exact id, or `None` when there is no
/// such template. Ids are case-sensitive and never localized.
#[allow(dead_code)] // the UI uses BUILTIN directly
pub fn body(id: &str) -> Option<&'static str> {
    BUILTIN.iter().find(|template| template.id == id).map(|template| template.body)
}

/// The slice of `body` after a leading YAML front-matter block, or `body` in
/// full when it has none.
///
/// A front-matter block is a first line of `---` (an optional UTF-8 BOM and
/// trailing whitespace are tolerated) closed by a later line of three or more
/// dashes or `...`, as in `lmdv-md`'s front-matter scan. Both LF and CRLF line
/// endings are accepted; the returned slice keeps the original endings. A
/// leading `---` with no closing delimiter is not a complete block, so the
/// whole body is returned unchanged rather than dropping content.
pub fn after_front_matter(body: &'static str) -> &'static str {
    let open_end = line_end(body, 0);
    let first = &body[..open_end];
    let first = first.strip_prefix('\u{feff}').unwrap_or(first);
    if first.trim_end() != "---" {
        return body;
    }

    let mut line_start = after_line(body, open_end);
    while line_start < body.len() {
        let end = line_end(body, line_start);
        let line = body[line_start..end].trim_end();
        let dashes = line.bytes().take_while(|byte| *byte == b'-').count();
        let is_close = (dashes >= 3 && dashes == line.len()) || line == "...";
        if is_close {
            return &body[after_line(body, end)..];
        }
        line_start = after_line(body, end);
    }

    // Only an opening delimiter: no complete block to strip.
    body
}

/// Byte offset of the next `\n` from `start`, or the end of `text`.
fn line_end(text: &str, start: usize) -> usize {
    text[start..].find('\n').map_or(text.len(), |offset| start + offset)
}

/// Byte offset just past the `\n` at `end`, when there is one.
fn after_line(text: &str, end: usize) -> usize {
    if text.as_bytes().get(end) == Some(&b'\n') { end + 1 } else { end }
}
