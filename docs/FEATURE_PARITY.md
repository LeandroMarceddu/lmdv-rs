# Feature parity — implementation strategy

This document is the **bridge** between the behavior spec and the implementation plan. It does not duplicate the behavior spec.

| Document | Question it answers |
|---|---|
| [`BEHAVIOR_SPEC.md`](BEHAVIOR_SPEC.md) | What exactly does the app do? (342 behaviors, source refs, priorities, acceptance criteria, fixtures) |
| [`PARITY_CHECKLIST.md`](PARITY_CHECKLIST.md) | Which behaviors are done? (generated checkbox list, one per behavior) |
| **This file** | How will `lmdv` implement each area in Rune, in which phase, and where are the real gaps? |

**Rule:** every behavior in `BEHAVIOR_SPEC.md` is in scope. A behavior is either implemented, an approved `substitute`, or an `accepted-gap`. Nothing is silently dropped.

---

## 1. Status by area

Counts are generated from the behavior spec by `scripts/gen-parity-checklist.py`.

| Area | Prefix | Rows | P0 | P1 | P2 | Rune approach | Phase | Gate |
|---|---|---:|---:|---:|---:|---|---|---|
| Reading and viewer | R | 30 | 16 | 14 | 0 | reuse + build | 2, 4 | Golden reading fixture |
| Tabs and windows | T | 35 | 16 | 17 | 2 | reuse (TabStrip) + build | 1, 8 | Routing/drag matrix |
| Editor | E | 40 | 22 | 16 | 2 | build on `TextEdit` (app block mode; upstream multi-caret) | 3, 5 | Edit/save/draft matrix |
| Markdown rendering | M | 34 | 19 | 13 | 2 | reuse + app renderer | 2, 4, 6 | `test-features.md` / math fixture |
| Full-window preview | V | 18 | 2 | 15 | 1 | build lightbox/table preview | 4 | Preview/table matrix |
| Share, print and export | X | 16 | 5 | 10 | 1 | build + Typst/OOXML | 7 | Export files open |
| File browser and folder search | F | 22 | 13 | 8 | 1 | reuse (`Tree`) + build | 2, 4 | Tree/search matrix |
| Outline, section line, history | O | 15 | 7 | 6 | 2 | build | 2, 4 | Scroll-spy/section line |
| Command palette | C | 13 | 5 | 8 | 0 | reuse (`Palette`) + build | 4 | Fuzzy/modes/modifiers |
| Links and media | L | 15 | 10 | 4 | 1 | build + `ImageCache`; Rune `Player` (local, Linux) | 2, 4 | Link matrix |
| System, CLI and file integration | S | 27 | 15 | 6 | 6 | build + Rune prefs/dirs | 1, 10 | Double-click/CLI |
| Window chrome | W | 10 | 2 | 4 | 4 | build (own 32 pt titlebar, ADR-030) | 8 | Resize/close/theme |
| Drag and drop | D | 8 | 2 | 5 | 1 | reuse + build + spike | 4, 8 | Drop/tab matrix |
| Help, start page, notices, rating | H | 13 | 3 | 4 | 6 | build | 2, 9 | Start/help/notices |
| Accessibility | A | 15 | 4 | 11 | 0 | reuse (AccessKit) + build | 9 | `--tree` + Orca |
| Internationalization | I | 11 | 4 | 5 | 2 | reuse (`rune-i18n`) + build | 9 | Six locales |
| Persistence | P | 20 | 7 | 9 | 4 | reuse (`AppDirs`) + build | 2, 3 | Restart/crash matrix |

**Totals:** 342 behaviors, 152 P0, 155 P1, 35 P2 (see the checklist for exact counts).

---

## 2. How Rune maps to the specification

### 2.1 Reading and Markdown (R, M, L)

**Reuse:** `rune-kit::markdown` already renders CommonMark, GFM tables, task lists, strikethrough, custom autolinks, syntax-highlighted code, images (block-level), native Mermaid, selectable text with browser-grade copy, and source-mapped find/highlight. This is a strong base for the viewer.

**Patch/extend:** the parser enables only strikethrough/tables/task lists (`parser.rs:466`). We need:

| Behavior | Approach |
|---|---|
| Footnotes | Enable `pulldown-cmark` footnotes in the vendored parser; add reference/definition blocks and backlinks. |
| GitHub callouts | Detect `> [!KIND]` at block-quote start; render per-kind card (icon/color/title). `rune_kit::notes::Note` exists but styles every kind the same. |
| YAML front matter | Strip before parse; render a collapsed block + table; exclude from print/copy/DOCX. |
| Heading anchors / legacy ids / reserved ids | Slugger in `lmdv-markdown`; attach keys/ids to heading blocks; keep legacy ids for old links/positions. |
| `[TOC]` | Build from parsed headings after the marker; real document content. |
| Raw HTML subset | `pulldown-cmark` currently drops HTML. Map a whitelist (`br`, `kbd`, `sup`, `details/summary`, `picture/source`, `img`, `video/audio`, `figure/figcaption`, safe `a/span`) to native elements; show tagfiltered tags as text; hide unknown tags. Full HTML/CSS is out of scope. |
| Inline images | Rune's upstream `InlineImage` supplies inline images with ascent/descent; `lmdv-markdown` renders block and inline forms. |
| Sticky table header | `lmdv-render` emits a sticky header sibling and translates it with the table. |
| Wide tables / bottom scrollbar | `lmdv-render` uses Rune's `scroll_wide` plus the proxy scrollbar / header translation. |
| Math | RaTeX (pure Rust, KaTeX-compatible) → cached rasters; inline via upstream `InlineImage` (no local patch). |
| Mermaid | Reuse `rune-mermaid` (17 diagram families). Unsupported or invalid types keep their source with a localized error. |

**Media:** `ImageCache` handles PNG/JPEG/WebP/SVG; relative path resolution and network-path refusal are app code. Rune's `Player` has native backends on Linux (#5324), Windows and macOS (`macos-media`/`windows-media`), so local video/audio play inline; a failed or non-local source keeps the placeholder + “Open externally” (`L-MEDIA`). Local `<track>` subtitle/caption files (WebVTT, SRT fallback) load off the UI thread, render inline `<b>/<i>/<u>` styling and WebVTT align/line/position/size cues as overlays on the frame, and offer selector chips for multiple local tracks; HTML/EPUB exports embed local tracks. Cue classes/animations/vertical writing, SRT positioning and the local-only size/cue caps remain (OI-258). GitHub light/dark image variants are app-side (`<picture>`/`#gh-dark-mode-only`).

**Selection/copy:** Rune's `selectable` + `copy_source` covers cross-block selection, list markers, table tabs and source copy. Rich selection copy (X-03) is app-side and block-granular; whole-document rich copy (X-13) uses the same serializer.

### 2.2 Editor (E)

**Hard constraint:** Rune's `TextEdit` is excellent for a field but **not** for a whole large document. Measured: 12 ms/keystroke at 50 KB, 46 ms at 200 KB in one field; one field per block is 0.8 ms / 2.6 ms. Undo stores full snapshots (128 steps / 1 MiB). (`research/27-long-note-editing.md`.)

**Decision (ADR-016, implemented P3-04a):** two modes behind one `EditorSession`. Single-field while `len <= 64 KiB && lines <= 1500`; one `TextEdit` per blank-line block above that, virtualized with `El::virtual_rows`, a global journal so `Ctrl+Z` spans blocks, blank-line split/merge and Tab indent. The mode is chosen when the session starts (`Auto`/`Block` pref) and does not flip mid-session. Cross-block selection in block mode is a documented substitute. SP-03 typing benchmarks were run and OI-064 is fixed.

**Built app-side:**

- Find/replace engine with literal, case, whole-word and regex options (P3-03).
- Multi-caret via upstream Rune `TextEdit`: `Ctrl+D` selects/adds the next occurrence, `Ctrl+Alt+↑/↓` add carets above/below in the active field (active block in block mode), and Ctrl/Cmd+click (`MultiCaretClick::Primary`) adds a caret in every app text field.
- Spellcheck with `spellbook` and Hunspell dictionaries, underline spans in both editor modes, and suggestions appended to Rune's field menu (OI-174 fixed); the Settings switch appears only with a dictionary available, while the Settings dictionary row always offers importing a `.dic`/sibling `.aff` pair into the app data folder with a live reload.
- Format bar with Insert/Tools menus, `/` menu, line commands, comment toggle and go-to-line.
- Preview scroll sync and double-click-to-source.
- Drafts, EOL/BOM preservation, conflict guards, watcher integration.
- Rich paste/drop images into `assets/`.

A gutter/line-number column is not implemented; go-to-line uses line numbers instead.

**Reuse:** IME, undo groups, selection, rich clipboard, span overlays, pills (useful for mentions, not Markdown), text measurement.

### 2.3 Tabs, windows and shell (T, W, D)

**Reuse:** `rune-kit::shell::TabStrip` (reorder, tear-out, handoff, overflow, hover card), `SplitView`, `Sidebar`, `Toolbar`, `Page`, `Tree`, `Table`, `Palette`, `Menu`, `Dialog`.

**Build:** document registry shared across windows, launch routing, tab state, close guards, reopen stack, cross-window moves.

**Platform limits in Rune (updated for ADR-030; current behaviour is in README.md and STATUS.md):**

| Behavior | Rune reality | Plan |
|---|---|---|
| Custom themed titlebar | Rune provides a custom frame on Windows/macOS and a Linux frame (Rune's GPU Wayland CSD / native fallback); lmdv draws its own 32 pt title row above the shell (ADR-030). | **Done** (W-01/W-02/W-04): Linux `own_frame(true)` with app-drawn flat captions, Windows Rune captions/Aero Snap with palette caption ink via `Cx::caption_color` (OI-252 fixed), macOS traffic lights, `RUNE_LINUX_FRAME=0` native Linux fallback; bare X11 falls back to square corners when no compositing manager owns `_NET_WM_CM_S{screen}` (OI-253 fixed for Linux). Windows 11 DWM rounding was runtime-verified 2026-12-18; Rune #10071 provides public `El::modal_exempt` and `SplitView`/`Toolbar` drag/titlebar opt-outs, fixing OI-251/254. |
| Tear-out under pointer | `TabTearOut::screen_point` is `None` on Wayland; winit cannot position windows there. X11 works. | T-20: **done/X11** release-only tear-out and drop via in-process transfer; Wayland/headless use the tab menu (substitute). |
| Cross-window tab drop | Needs pointer across windows; no cross-window capture. `TabTearMove` + window placements can hit-test on X11; Wayland has no window positions. | T-22: **done/X11** in-process transfer with clean-merge/dirty-refuse, hover slot and X11 hit-test; Wayland uses Move tab to window…/Move to new window (substitute). |
| Always-on-top | `always_on_top` is a no-op on Wayland. | W-07: X11 works; Wayland `accepted-gap`. |
| Drag-out to other apps | Unsupported on Wayland/X11. | D/README drag-out: `n/a`; use Save/Export. (The app itself does not drag files out.) |
| Single instance | Rune's single instance forwards links but not bare paths; lmdv owns its socket route. | **Done:** Unix socket with cwd, `--line`, fragment and activation token (`lmdv-io::instance`); Windows named mutex + named pipe (OI-155 user-confirmed). |

### 2.4 Export, print and preview (X, V)

Rune has no PDF/print/DOCX writer, and its `--html` is a first-paint scene export rather than semantic Markdown. lmdv builds `ExportDoc` from `MdDoc` and serializes it itself.

**Delivered:**

- **HTML (P5-01, done):** `lmdv-export::export_html` writes one self-contained file: semantic tables/code/quotes/anchors, data-URI images, diagrams as SVG data URIs, formulas as 2× PNG with TeX in `alt`, `file:///` links, TOC, print CSS, no scripts. Reader theme/size never reach it (X-10).
- **EPUB 3 (done):** palette command (`share.export-epub`); packages the self-contained HTML export into an EPUB 3 container with extracted images, nested heading navigation and plain-text nav labels per EPUB 3.
- **DOCX (P5-02, done):** deterministic OOXML with real Heading1–6 styles, lists/numbering, GFM tables, callouts, code, hyperlinks, embedded images/diagrams, math 2× PNG with TeX alt, `footnotes.xml` (OI-077 fixed), a real Word TOC field (OI-078 fixed) and A4 print style. **Accepted substitute (user, 2026-11-13, OI-066):** formulas stay 2× PNG with TeX alt; DOCX OMML, rich-copy MathML and selectable/searchable math remain gaps.
- **PDF (P5-03, done):** Typst 0.15 in-process A4 layout: header title · localized date, `page / pages`, h1 page breaks, tables with repeated headers and wide-table fitting, callouts, code, embedded images/math with tagged `/Alt`, system-font fallback and deterministic output. Print = this PDF + the system viewer. CI explicitly validates the two evidence PDFs with qpdf/pdfinfo/pdftotext. Residuals: long code/tables may split, U+200B below the floor, raw HTML follows the parser subset (OI-088/134).
- **Share app wiring (P5-04a/b, done):** toolbar/`Ctrl+Shift+E` menu, one background export job, atomic save dialogs and notices, Print = temp PDF + system viewer, whole-document rich copy and block-granular selection copy (X-03) with Markdown fallback, table TSV (X-16).
- **PNG/SVG:** the lightbox serializes diagrams through upstream `rune_mermaid::render_svg` / `Drawing::to_svg`, copies 2×/4× PNG and saves PNG for pictures and diagrams, and offers diagram-only Copy as SVG (`image/svg+xml` + plain-text offer) and Save as SVG…; exports embed Mermaid SVG where the format allows and rasterize it for DOCX/PDF. There is no SVG document export.
- **Rich copy:** app-side HTML serializer; math stays the accepted 2× PNG (no MathML).
- **Preview:** custom `Drawing` lightbox with pan/zoom for images and diagrams; table preview with filter/sort/zoom and a frozen first column.

### 2.5 Platform, persistence, i18n and accessibility (S, P, I, A)

**Reuse:**

- `rune::AppDirs` (XDG config/data/cache/state/logs) for path resolution; our own store thread handles the JSON files (Rune's `Prefs` rewrites synchronously and is not used for hot paths).
- AccessKit/AT-SPI, `El::role/label/...`, `Runtime::accessibility_json`, `--tree`.
- `rune-i18n` for six catalogs; system language detection + override.
- Rune clipboard (text + HTML on Linux, images), file dialogs via XDG portal, drop-files, open-url (`http/https/mailto`), tray/global shortcuts optionally.
- System fonts with CJK/emoji fallback; bundle a serif reading face (Rune has no serif slot; use `Family::Named`).

**Build:** recents/positions/drafts/session/tree state (Rune has no document store), file watchers (notify), single-instance file routing, portable mode, Linux MIME/.desktop/launcher, spellcheck, font picker (query fontconfig; Rune has no public font list), path rules (POSIX, case-sensitive, refuse network/device paths).

**Windows-only items:** S-07/08/09/11/15/25, W-03/05/06/08, X-05, I-05, S-16/17 — record as `n/a` or Linux substitutes in the checklist.

---

## 3. The genuinely hard items

| # | Item | Why hard | Outcome |
|---|---|---|---|
| 1 | Inline math | Needed a non-square inline image with baseline/ascent/descent. | Resolved upstream: Rune #2743 supplies `InlineImage` metrics/rise/labels; lmdv uses `El::inline_image`/`MathImage` with no local patch. Formulas remain raster images (OI-066). |
| 2 | Long-document editing | Whole-document `TextEdit` is 12–46 ms/keystroke at 50–200 KB, and undo is full snapshots. | Two-mode editor chosen: single field up to 64 KiB / 1500 lines, virtualized block mode above; measured threshold kept (OI-064 fixed). |
| 3 | PDF/print | No page model in Rune; a second layout engine is mandatory. | Typst 0.15 in-process PDF; print = temp PDF + system viewer; non-pixel-identical output accepted (X-04 substitute). |
| 4 | HTML subset | Rune has no HTML/CSS engine; only a whitelist mapped to native elements is realistic. | Tag-filtered allowlist subset implemented in `lmdv-md`/`lmdv-render`; `<figure>`/`<figcaption>` are parsed, drawn and exported and `<sub>`/`<sup>` use Rune's span baseline offset. Accepted limit OI-139 (`<details>` body after a blank line, span-table alignment). |
| 5 | Cross-window tab drag | No cross-window pointer capture; Wayland has no window positions/screen points. | X11 tear-out/drop implemented; Wayland uses Move tab to window…/Move to new window (T-20/T-22 substitute). |
| 6 | Custom Linux titlebar | Rune's early Linux frame had no interactive edge resize. | ADR-030 (supersedes ADR-007/028): lmdv draws its own 32 pt titlebar on Linux, Windows and macOS, with `RUNE_LINUX_FRAME=0` native Linux fallback; bare X11 now falls back to square corners without a compositing manager, and Windows 11 DWM rounding was runtime-verified 2026-12-18. Rune #10071's `El::modal_exempt` and `SplitView`/`Toolbar` `window_drag`/`titlebar` hooks replace the old titlebar workarounds (OI-251/254 fixed). |
| 7 | SVG export | Rune originally had no public display list and `rune-mermaid`'s scene was private. | Upstream `rune_mermaid::render_svg`/`Drawing::to_svg` provides static Mermaid SVG; exports embed SVG/PNG and the lightbox offers diagram-only Copy/Save SVG (OI-255 fixed, V-08 done); there is no SVG document export. |
| 8 | Linux spellcheck | Rune's checker is a stub on Linux. | Implemented app-side: `spellbook` + Hunspell dictionaries, underline spans in both editor modes, suggestions appended to Rune's field menu (OI-174 fixed); the toggle is hidden without a dictionary, and Settings offers importing a `.dic`/`.aff` pair with live reload. |
| 9 | Multi-caret | `TextEdit` originally had one anchor/focus and no secondary caret API. | Landed upstream in Rune `TextEdit`; lmdv wires `Ctrl+D`, `Ctrl+Alt+↑/↓` and Ctrl/Cmd+click in the active field (active block in block mode). |
| 10 | Rune pre-release | Pinned rev, no PRs; early pins required repeating five `[patch.crates-io]` vendor dirs, and at `efca0b55` Rune retired its forked vendor tree. | Vendor whole pinned workspace with zero local patches since v0.14; the root workspace has no `[patch.crates-io]`; bumps are upstream copies plus app API/golden adaptations. |

---

## 4. Substitutions and accepted gaps

| Behavior | Specified | Planned | Status |
|---|---|---|---|
| W-01/02/03/05/06/08 | Themed draggable titlebar, caption buttons, Snap zones | lmdv draws a 32 pt title row on all platforms (ADR-030): Linux flat app-drawn captions with `RUNE_LINUX_FRAME=0` native fallback, Windows Rune captions/Aero Snap/snap layouts with palette caption ink, macOS traffic lights; only the title row drags. Bare X11 falls back to square corners when no compositing manager is present | **done** for W-01/W-02/W-04; W-03/05/06/08 n/a on Linux (Windows uses Rune's custom frame); Windows 11 DWM rounding runtime-verified 2026-12-18 |
| T-20 / T-22 | Tear-off placed under pointer; drop on another window | X11 tear-out/drop works via in-process transfer; Wayland has no window positions and uses compositor-placed tear-out / Move tab to window… | **substitute** (X11 exact; Wayland menu/compositor fallback) |
| W-07 | Always-on-top | X11 works; Wayland no-op | **accepted-gap** on Wayland |
| X-04 | System print dialog | PDF + system viewer/print | **substitute** |
| X-15 | PDF parent folders | One stricter rule for every format: an existing canonical parent is required and folders are never created | **substitute** (user 2026-11-24) |
| X-08 | Native Word equations (OMML) | DOCX uses 2× PNG math with TeX in `descr`/`title`; OMML deferred | **accepted substitute** for formulas (OI-066, user 2026-11-13); DOCX footnotes (OI-077) and Word TOC field (OI-078) are done |
| X-08 / V-08 | SVG export and preview copy menu | Exports embed Mermaid SVG/PNG; the lightbox offers Copy 2×/4× PNG, Copy as SVG, Save PNG…, and Save as SVG… for diagrams (pictures have no SVG rows); no SVG document export | **done** (OI-255 fixed, 2026-12-18) |
| S-07/08/09/25 | Windows associations, New template, recent/jump list, alias | XDG MIME, `~/.local/bin`, app recents; `.desktop` actions optional; Settings → **Make default…** applies the XDG association in one press (`lmdv_io::assoc::linux`); the installer writes a `~/Templates` New-document template (DE dependent) | **substitute** |
| S-11/15/16/17, W-03/05/06/08, I-05 | Store/MSIX/WebView2-native behavior | Not applicable | **n/a** |
| M-12 | Full Mermaid 11 | 17 native families; unsupported/invalid → source code block with localized error | **substitute** |
| R-20/X-03 | Rich copy of a selection | `Ctrl+C` on an article selection maps its top-level blocks to the source range and exports the rich fragment + selected text; block-granular. `Ctrl+Shift+C` stays whole-document | **done** |
| R-07 | Space pages the article even with a control focused | Keyboard focus on an interactive control keeps Space activation (accessibility-first); PageDown always pages and Space pages with the article/block focused | **substitute** (OI-161, user 2026-11-20) |
| R-19 | Find reveal centring and landing flash | Find reveal centres from painted highlight boxes (including exact inner-scroller x); the static 1.2 s landing band and the outline list wrapper remain accepted substitutes | **substitute** (OI-163, geometry halves fixed) |
| T-17 | Tab strip wheel translation and overflow timing | Plain vertical wheel scrolls the strip horizontally; the ⌄ is predicted on the first eligible frame. T-09's digit fallback uses `tx.physical_key()` | **done** (OI-166 wheel half) |
| E-32 / S-16 | Native spelling suggestions menu | Underlines and engine suggestions appended to Rune's built-in field menu in source and block fields | **done** (OI-174) |
| P-11 | Flat `editor-spell` key | Stored as `prefs.json` `editor.spellcheck`; off survives restart | **substitute** (OI-175) |
| Section line / sticky table | Per-frame focus query and measured header height | Poll-time focus tracking for keyed focusables; the sticky band uses the measured header bottom | **substitute** (OI-141 focus half only) |
| F-20 | Drag the inner pane edge; arrows on the grip; double-click resets | Drag, double-click reset and persisted widths work; the grip is focusable with plain/Shift arrows, a visible ring and localized labels | **done** (OI-179) |
| E-14 | Opening another document while editing a dirty buffer asks “You have unsaved changes. Discard them?” | No prompt: each tab keeps its own editor session, undo and crash draft, so switching documents discards nothing. Every destructive path (tab/window/native close, quit) still asks Save / Don't save / Cancel, and a save in flight defers the close. | **substitute** (user, 2026-11-18) |
| T-SHARED | A file may be edited independently in two windows (CodeMirror buffers + conflict detection) | One canonical buffer + one editor lease; other windows are live viewers; explicit takeover | **substitute** (ADR-004/023) |
| T-28 | No tab restoration across a full restart (only window geometry) | Session restore is an intentional extension; editor text comes from drafts | **extension** |
| E-MULTI | Multi-cursor (`Ctrl+D`, add cursor above/below) | Upstream Rune `TextEdit` multi-caret: `Ctrl+D` selects the word/adds the next occurrence and `Ctrl+Alt+↑/↓` add carets above/below in the active editor field (active block in block mode); Ctrl/Cmd+click adds a caret in every app text field. Rune paints carets and applies edits across all of them | **done** (E-29) |
| E-SPELL | WebView2 spellcheck follows the UI language | Spellbook (Hunspell) engine in `lmdv-edit`, system/user dictionaries, underline spans in both editor modes, suggestions appended to Rune's field menu (OI-174 fixed); toggle hidden without a dictionary and Settings offers importing a `.dic`/`.aff` pair with live reload; locale chosen at first scan with English fallback | **implemented (Linux)** |
| M-28 | Local `<track>` subtitles | Rune's web-only text-track helpers do not apply to native windows; the parser keeps `<track>` metadata, the renderer forwards subtitle/caption tracks to `MediaResolver` and overlays styled/placed cues on the frame with track-selector chips, and `AppMedia` parses local WebVTT/SRT files off the UI thread (2 MiB/4,096-cue caps), supports track selection and poster thumbnails; HTML/EPUB exports embed local tracks (OI-065 fixed). Residual cue classes/animations/vertical writing/SRT positioning and caps remain (OI-258) | **done** (native substitute) |
| L-MEDIA | Video/audio playback in the document | Local relative video/audio play inline through Rune's native `Player` backends on Linux (GStreamer 1.0 + codec plugins, runtime-validated), Windows (Media Foundation/WASAPI) and macOS (AVFoundation; playback and subtitle overlay runtime-verified 2026-12-18); failure or a non-local source keeps the placeholder + “Open externally”. Local `<track>` WebVTT/SRT subtitles load off the UI thread, render styled/placed cues over the frame with track-selector chips, and embed in HTML/EPUB exports; cue classes/animations/vertical writing/SRT positioning remain OI-258 | **done** |
| X-SVG | Copy/save diagram SVG | Upstream `rune_mermaid::render_svg` / `Drawing::to_svg` provide static SVG; HTML/EPUB/rich-copy exports embed it, DOCX/PDF rasterize it, and the lightbox offers Copy/Save SVG for diagrams plus 2×/4×/Save PNG. There is no SVG document export | **done** (OI-255 fixed, 2026-12-18) |
| S-RECENT | Windows Recent items + jump list | In-app recents; optional XDG recent-manager integration later | **substitute/gap** |
| H-RATE | Store rating prompt | Not applicable on Linux | **n/a** |

Any new gap must be added here and to the checklist with the user's approval. P0 gaps block release.

---

## 5. Phase mapping

| Phase | Parity areas/IDs |
|---|---|
| 1 — Linux shell/open | S-01–S-06, S-12, S-18–S-24, T-16, T-29/30 |
| 2 — Reading | R-01–R-30, M-01–M-10/13/14/21/25, T-01–T-12/26/33/34, N/outline O-01–O-11, F-01–F-18, L-01–L-15, P-01–P-09 |
| 3 — Editing | E-01–E-19/21/24–E-40, M-34, X-02 (selection), P-06/P-19 |
| 4 — Reader completeness | M-11/12/15–M-20/M-22–M-33, V-01–V-18, B/table X-16, T-13–T-15/17–T-25, D-01–D-08, O-12–O-15 |
| 5 — Editor completeness | E-20/E-22/E-23, multi-cursor E-29, spellcheck E-32, format bar/slash |
| 6 — Math | M-15–M-18/M-33, math export |
| 7 — Export/print | X-01–X-15 |
| 8 — Windows/tabs/shell | T-20–T-28/T-31/32/35, W-01–W-10, D-04–D-08 |
| 9 — i18n/a11y/polish | A-01–A-15, I-01–I-11, H-01–H-13, S-26, P-10–P-20 |
| 10 — Packaging/audit | S-07–S-09/S-25, all checklist rows |

Some IDs appear in two phases because their first slice lands earlier and their full behavior later (e.g., editing basics vs format bar).

---

## 6. Definition of done

A behavior row is done when:

1. Its acceptance criterion in `BEHAVIOR_SPEC.md` passes on Linux.
2. The checklist line is `[x]`.
3. Evidence is linked from the checklist or the phase status: unit test, `--snap` golden, `--tree` assertion, scripted interaction, or a manual note with the environment.
4. If it is a substitute/gap, this file says so and the user has accepted it.

At each phase gate:

- Count checklist rows by area/priority.
- Compare against the phase mapping.
- Run the golden/tree/perf gates in `docs/TESTING.md`.
- Do not start the next phase with an unexplained P0 gap.
