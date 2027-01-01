# Changelog

Notable changes, newest first. Detailed notes live in `docs/releases/` where a
release has them. "Unreleased" is on `main` but not yet tagged.

## [Unreleased]

## [0.18.2] — 2027-01-01

### Fixed

- Tables whose unbreakable-word floors fit the reading column now shrink their
  wrapping columns to absorb a floor correction, instead of leaving the table
  slightly wider than the column and showing a horizontal scrollbar / proxy
  bar. The full-window table preview uses the same floor-aware distribution.

## [0.18.1] — 2026-12-29

### Fixed

- The reader now clips scrolled headings, tables and code to the article
  viewport again, and context menus, the sidebar and the settings footer no
  longer show ghost icons or math images. Rune's `layer-effects` feature is
  now enabled in the workspace dependency so clipped and faded layers are
  composited in isolation.
- The Settings page selector hugs its General / Keyboard shortcuts / Theme
  editor tabs with a 20 pt outer margin instead of stretching its bordered
  groove across the dialog panel.

## [0.18.0] — 2026-12-19

### Added

- Inline SVG now supports safe `<style>`/inline CSS for presentation paint,
  compound/class/id/tag selectors with cascade/inheritance, `<symbol>` and
  nested `<svg>` with `<use>` width/height/viewBox sizing, exact affine radial
  gradients on transformed shapes, and sampled gradient strokes preserving
  caps/joins/dashes (bounded; midpoint fallback past budget).
- Subtitle cues now render inline `<b>/<i>/<u>` styling and WebVTT
  align/line/position/size placement as overlays on the video frame; multiple
  local subtitle/caption tracks get selector chips, poster images render as
  thumbnails/fallbacks, and HTML/EPUB exports embed local `<track>` files
  (data URIs in HTML, media files + manifest entries in EPUB).
- `<sub>`/`<sup>` now shift their baseline through Rune's
  `span_baseline_offset` (raised superscript, lowered subscript) instead of
  shrink-only glyphs.
- Ctrl/Cmd+click multi-caret now works in every app text field.
- The titlebar uses Rune's public `El::modal_exempt(true)` chrome hook, and the
  shell uses `SplitView::titlebar(false).window_drag(false)` so only the app's
  32 pt title row drags; the old `rune-frame`/`rune-caption` keys, negative
  sidebar margin and drag shields are gone (OI-251/OI-254 fixed).
- Notched mouse-wheel reading now forwards each notch through Rune's native
  `Tx::forward_wheel_with` with a speed-aware spring curve and `keep_handler`,
  keeping Rune's clamping, velocity-retaining retargeting and scroll chaining.
  The reader derives scroll-dependent state from unscrolled layout on the frame
  clock and the progress hairline is a live value, so ordinary notches and
  glide frames rebuild no reader view (OI-201).

### Changed

- Rune pin moved from `f968704` to `efca0b55` (#10044 and #10071), updating
  the rune crates for Rune's split runtime; the root workspace no longer patches
  its retired forked dependency tree. HTML export fallback Mermaid source is now
  syntax-highlighted because Rune's highlighter recognizes `mermaid`.
- Rename/move link scanning covers the folder browser root (when the document
  is inside it), the source and destination folders and open-document folders,
  in addition to open documents; each root is bounded to 4,000 Markdown files.
- Folder-wide replacement and search behavior documented limits; accepted
  residuals for SVG (`clip-path`/masks, radial focal offsets, spread repeat/
  reflect, external/linked CSS) and subtitles (cue classes/animations/vertical
  writing, SRT positioning) remain tracked in OI-257/OI-258.

## [0.17.0] — 2026-12-18

### Added

- The table grid has a structure toolbar: insert/delete/move rows and columns
  and set the active column's alignment. Structural and alignment changes write
  back to the GFM table as one undoable step, and the delimiter row regenerates
  when alignment or column count changes.
- Raw HTML `<figure>`/`<figcaption>` render as a labelled figure with a muted
  caption, and survive HTML/EPUB/rich-copy exports plus DOCX/PDF conversion.
- Inline SVG now draws `stroke-dasharray` dash patterns, linear and radial
  gradients, and local `<defs>`/`<use>` references with recursion, expansion and
  definition bounds; CSS stylesheets and `clip-path` remain unsupported.
- Spellcheck settings now offer a dictionary picker: choose a Hunspell `.dic`
  with its sibling `.aff`, and a worker installs the pair in the app data folder
  and reloads spellcheck live.
- Rename/move link rewriting now covers raw HTML `<a href>` spellings and
  Markdown labels, destinations and titles that span lines.
- Reader find gained a case-sensitivity toggle, cross-run regex/whole-word
  matching within an inline block, and searches front matter, generated TOC
  labels, custom callout titles, math TeX, Mermaid source and raw HTML.
- Modifier-click (`Ctrl/Cmd+click`) adds multi-carets in the source editor and
  block-mode fields.
- Local video/audio playback now runs on Windows and macOS as well as Linux
  (Rune's native media backends), and local `<track>` subtitle/caption files
  (WebVTT and SRT fallback) load off the UI thread and render with the playing
  media below the video frame.
- The Windows custom-frame caption glyphs now take the active palette's ink
  (`Cx::caption_color`, including sepia/black), and Linux bare-X11 sessions
  without a compositing manager fall back to square window corners instead of a
  transparent rounded surface (the floating hairline border stays).
- Releases now publish a detached GPG signature for the Linux AppImage next to
  `SHA256SUMS.asc`; Windows binaries are Authenticode-signed when the optional
  signing secrets are configured. CI gained a macOS compile-check job and an
  explicit qpdf/poppler PDF validation step.

### Changed

- Folder-wide replace limits are now 4,000 files, 8 MiB per file, 64 MiB total
  and 20,000 matches; the browser listing keeps its 2,000-file cap through a
  separate capped tree walk.

## [0.16.1] — 2026-12-18

### Added

- Diagram previews in the lightbox now offer **Copy as SVG** (static SVG
  markup on the clipboard as `image/svg+xml` plus a plain-text fallback) and
  **Save as SVG…** (localized `.svg` default name, SVG filter, atomic worker
  save), completing V-08 / OI-255. Picture menus stay PNG-only. No locale keys
  or Rune changes were needed.

## [0.16.0] — 2026-12-15

### Changed

- lmdv now draws its own 32 pt titlebar on Linux, Windows and macOS (ADR-030):
  the app mark and window title sit left, with flat Windows-style
  minimize/maximize/close buttons on Linux and Rune's caption buttons on
  Windows; macOS keeps its native traffic lights and a centred document title.
  The toolbar loses the duplicated centred title, presentation mode and OS full
  screen hide the row, and it stays above modal scrims so window buttons keep
  working. Linux now defaults to lmdv's own frame everywhere
  (`RUNE_LINUX_FRAME=0` keeps the native frame), with centered caption glyphs,
  10 pt rounded window corners while floating, and a slightly darker 0.5 pt
  hairline border around the outer edges (square, borderless when maximized or
  full screen). Only the title row moves the window: the toolbar, the 8 pt
  strip above the main card, the left sidebar's former empty title band (now
  folded away so the folder header sits directly under the titlebar) and single
  tab slots no longer drag it.
- The titlebar now shows the real lmdv app icon (ink tile, warm page, ochre
  ribbon) instead of the monochrome page glyph, and the toolbar's settings
  button uses a two-slider "preferences" icon instead of the gear that read as
  a brightness sun.
- Rune pin moved from `6ddd9948` to `f968704` (448 commits, including rune#7579):
  the reusable `EditableGrid`/`GridEditState` and 2D TSV codec are now available,
  `TextInput::on_key_preview` and 1-based table ARIA coordinates are built in,
  Rune draws its own GPU Wayland CSD frame (`sctk-adwaita` retired, #7558), and
  `tiny-skia-path` is retired (#7559). The root `[patch.crates-io]` now repeats
  `wgpu`, `wgpu-hal`, `naga`, `winit` and `parley_engine`.
- The active block follows Rune's focused field key, because Rune now writes
  `TextEdit::focused` on focus sync; the table preview's viewport takes the
  modal's initial focus instead of its first zoom button.
- The table grid editor now runs on Rune's upstream `EditableGrid` and
  `GridEditState`: one shared cell editor, 2D selection, virtual-cell Tab/Enter
  traversal, TSV copy/paste/clear and grid ARIA come from Rune, while the GFM
  round-trip, the revision-guarded write-back and the app undo journal stay.
  The GFM header row stays an editable data row (Rune's header titles are not
  editable), drawn medium; wide grids scroll horizontally in an app wrapper.
  Escape now cancels the cell draft (a second Escape closes) and Delete clears
  the selected range, as spreadsheets do.
- The committed golden corpus was regenerated at this pin (it was stale since
  v0.11); captures now document the empty-`XDG_*` recipe so a themed prefs store
  cannot leak into the images.

### Fixed

- Waiting/headless image resolution waits for Rune's ready flag after
  `Image::wait()`, removing the `a_local_picture_resolves_and_decodes` CI flake.

## [0.15.0] — 2026-12-15

### Added

- Eight more local features (OI-221–OI-228): selection stats, modified-on tab
  badge, Markdown diagnostics, bounded save snapshots with restore, custom
  shortcut editor, live theme editor, git-aware browser badges/diff against
  HEAD, and offline EPUB export.
- Rename/move documents with link rewriting after a mandatory confirmation that
  lists every affected link; the moved document's own relative links follow it.
- Document bookmarks in the outline, regex and whole-word find in the reader,
  text transforms (case, sort/dedupe, renumber, extract selection) and
  wiki-link autocomplete.
- Folder-wide find and replace with a mandatory preview, regex capture
  expansion and conflict/dirty skips.
- Table grid editor: edit Markdown table cells directly on a grid with one
  active cell, TSV paste/copy and a grid undo journal.

### Fixed

- Asset cleanup follows watcher/load deletions and repeated paste/drop asset
  names are uniquified; presentation slides render Markdown; link peek anchors
  at the hovered link; content search includes untitled documents.
- Local time in the modified badge, selection-anchored stats, effective
  keycaps everywhere, full kit palette in the theme editor, git diff against
  HEAD from nested folders, nested EPUB navigation, cross-slide footnotes,
  no-rect hover peeks suppressed, and diagnostics using the real link resolver
  with bounded image-header pixel checks.
- Asset-cleanup failures now surface a notice; Settings can unbind shortcut
  overrides; diagnostics follows symlinks and verifies image dimensions;
  presentation shows only its referenced footnotes and truncates oversized
  slides at a safe byte boundary with a localized notice.

## [0.14.0] — 2026-12-12

### Added

- Fifteen new local features (OI-202–OI-216): workspace task inbox, structure
  minimap, copy anchor link, document templates, reading queue, local
  backlinks, full-text content search, link peek, named workspaces, table
  tools, compare two tabs, annotation sidecar, presentation mode,
  focus/typewriter mode and paste/drop asset manager.

### Changed

- Vendored Rune moved to `015f500` with the Linux Player backend; all seven
  rune-kit patches rebased into `rune-kit-core`. Local tests were removed from
  the vendored tree; upstream requests filed as rune#6727/#6728.
- Vendored Rune moved again to `6ddd9948` with **no local patches**: upstream
  #6729/#6728 replaced the last toolbar/tab-strip patches. The app uses
  `intrinsic_widths(true)` and `drag_threshold(5.0)` directly and enables Rune's
  raster-decoder features explicitly.

## [0.13.0] — 2026-12-08

### Added

- Rune moved to `f22ab04` (1,169 commits) with all seven local rune-kit patches
  rebased. R-19 find reveal now centres from the painted highlight boxes via
  `Tx::read_highlights_after_layout`, including exact horizontal centring of a
  wide table's inner scroller on the find path.
- `x11` is explicitly enabled in the root manifest: newer Rune gates X11 behind
  a feature that is off with `default-features = false`.

### Fixed

- Setting the default Markdown app from a moved Linux binary now replaces a
  stale generated wrapper with the running executable instead of reusing an
  entry whose target was removed by `cargo clean`.

## [0.12.1] — 2026-11-28

### Added

- A Small/Regular/Large toolbar button-size setting in Appearance; the Text size
  setting no longer carries an explanatory subtext.

## [0.12.0] — 2026-11-28

### Added

- Multi-select `Ctrl+O` via upstream `Tx::pick_files`: first file opens in
  front, the rest as background tabs in selection order (OI-002/T-32).
- Rune 230-commit wave through `af6b1fdd`, then `07bf8c5d3`, bringing automatic
  rest-time cache eviction, glibc `malloc_trim`, fractional inline-image
  metrics/rise/labels, a11y label substitution, inline-image highlight boxes
  and static Mermaid SVG export.
- SVG vector shapes for block and inline `<svg>`; entity-aware source maps,
  `details open`, and single inline `<picture>` objects.
- Tab/tree ARIA (`aria-controls`, `current`, `owns`, `position_in_set`), IME
  palette guard, Alt+arrow navigation, inline-picture hover help and verified
  native pinch.
- Bounded 256 KiB block journal with exact-undo barrier, open-fence canonical
  rescan, stable nested task keys, and a task save queue with Undo for
  buffer-only ticks.
- Exact stuck-table suppression from the measured header height (O-09) and
  plain vertical wheel scrolling over the tab strip (T-17).
- Mermaid error banners now carry the exact parser reason, and Windows language auto-detection uses the OS preferred-language list.
- Local rune-kit patches restore a flexing toolbar centre, per-name tab widths, the Saved tab check and 5 pt drag slop; plain link clicks now replace the current tab and carry `#section`.
- A pinned, non-focusable proxy scrollbar follows wide article tables; incremental scroll glide frames stay under 8 ms.
- A daily read-only check of GitHub's latest release shows a popup with a link; no download, install or updater (ADR-029).
- macOS release tarballs for Apple silicon and Intel are built on GitHub Mac runners.
- Session schema gains find/filter/pane state, frame clamping, restore flag,
  activation tokens, tear-out follow and dirty-state wake-ups.

### Changed

- All four local Rune patches retired: `vendor/rune/patches/` is empty and
  lmdv uses `El::inline_image` / `MathImage` instead of `Span::image`.
- `scripts/test-rune-patches.sh` now runs 330 upstream feature tests.
- Block menu gained a rich-copy row; block wire no longer clones drawn text
  per frame.

### Fixed

- Large-document RSS returns to the simple-file baseline after rest (Wayland
  ~594 → ~225 MB, X11 ~625 → ~258 MB); OI-199 closed.
- Queued task-conflict test made deterministic; Windows-only `Launch` test
  literal given defaults for the new fields.

### Added

- Linux CSD via Rune's `App::titlebar` (ADR-028), focusable localized pane
  grips, lone-tab window drag, browser-key navigation, and a real external-open
  confirmation dialog. Upstream #2744/#2745 APIs replaced the remaining
  substitutes: clipboard write acknowledgement, built-in field-menu spelling
  suggestions and multi-caret editing.

### Fixed

- C-12 palette ARIA, OI-001/OI-049 startup/image probe jobs, OI-024 parser
  find, OI-051 modal confirmation, OI-061 syntax cache, OI-102 row measurement,
  OI-108 clipboard ack, OI-174 field menu, OI-176 locale test seam, OI-179 pane
  grips and the flaky task-conflict test.

### Accepted substitutes

- Sub/Sup no longer shifts the baseline vertically (font size only), OI-200.
- OI-044's document-level proxy scrollbar and OI-054's incremental-scroll
  budget remain partial; OI-155 Windows runtime checks are manual.

## [0.11.0] — 2026-11-25

Rune bump to `f4ec14e`, upstream close veto, Linux/GPU input improvements, and
the P1/P2 parity batch. Signed `SHA256SUMS` with the Ed25519 release key.
[Full notes](docs/releases/v0.11.0.md).

## [0.10.0] — 2026-11-24

Editor and preview parity, Find in document, selection rich copy, outline
cursor, per-tab notices, recents cleanup, project site and signed checksums.
[Full notes](docs/releases/v0.10.0.md).

## [0.9.0] — 2026-11-23

Editor enter/sync fade, local-date PDF headers, file reveal and print cleanup,
image links, encoded paths, outline/jump reserves and table overflow fixes.
[Full notes](docs/releases/v0.9.0.md).

## [0.8.0] — 2026-11-21

Per-user default Markdown handler on Linux and Windows; article reuse and
wheel-glide tuning raised a 1200×860 scroll trace from 20 to 41 FPS.
[Full notes](docs/releases/v0.8.0.md).

## [0.7.0] — 2026-11-21

Full start page and notice kinds, in-page anchors, link policies and actions,
localized key overlay, and copy buttons for every code block.
[Full notes](docs/releases/v0.7.0.md).

## [0.6.0] — 2026-11-20

Wiki-style links, Ctrl/middle-click link placement, external Markdown drag and
drop onto the window or tab strip. [Full notes](docs/releases/v0.6.0.md).

## [0.5.5] — 2026-11-18

One document per file with symlink/hard-link identity and Save As collision
handling, Linux spellcheck engine, and accessible math labels.
[Full notes](docs/releases/v0.5.5.md).

## [0.5.0] — 2026-11-18

First native Rune-based Markdown viewer/editor release: Linux AppImage and raw
binary, Windows NSIS installer, unsigned checksums.
