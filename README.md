# lmdv

A native, cross-platform Markdown viewer and editor written in Rust with
[Rune](https://github.com/anomalyco/rune). GPU-rendered, with no webview.

<img src="site/assets/reader-sepia.png" alt="lmdv reading a Markdown document in the sepia theme" width="860">

**Latest release: v0.18.2** ·
[Download](https://github.com/LeandroMarceddu/lmdv-rs/releases/latest) ·
[Website](https://leandromarceddu.github.io/lmdv-rs/)

Linux is the validated daily-use target: Wayland and X11, with lmdv's own
32 pt titlebar and rounded window frame (`RUNE_LINUX_FRAME=0` keeps the native
frame). Windows and macOS draw a 32 pt title row too: Rune's caption buttons and
Aero Snap on Windows, native traffic lights and a centred document title on
macOS. Windows ships an installer and its core runtime checklist was manually
confirmed. The titlebar (palette caption ink and Windows 11 corner rounding),
inline media playback and the subtitle overlay were runtime-verified on Windows
and macOS (2026-12-18); the 0.18 SVG, subtitle-placement and scroll changes,
the 0.18.1 layer-clipping and Settings fixes, and the 0.18.2 table-width fit
are covered by tests and headless captures. CI compile-checks both platforms.

## What it does

- Opens `.md` files by double-click (Linux and Windows handler), file
  drag-and-drop (X11 and Windows; Wayland does not deliver external file drags),
  command line or the folder browser, with single-instance routing, multi-select
  open, session restore and crash recovery.
- Reads GitHub-flavored Markdown with tables, live task lists (ticks write with
  Undo), footnotes, GitHub callouts, flat YAML front matter, `[TOC]`,
  syntax-highlighted code with copy, local images and GitHub dark/light
  `<picture>` images, an allowlisted raw HTML subset (including
  `<figure>`/`<figcaption>` and baseline-shifted `<sub>`/`<sup>`), inline SVG
  (shapes, transforms, dash patterns, gradients, local `defs`/`use`/`symbol`
  sizing, sampled gradient strokes and safe SVG CSS), 17 Mermaid diagram
  families (unsupported types keep their source with an error), GitHub-rules
  math, and local video/audio playback with local WebVTT/SRT `<track>`
  subtitles (inline styling, WebVTT placement and a track selector) on Linux,
  Windows and macOS.
- Remembers per-file reading positions, recent files, themes and text settings,
  and restores windows, tabs and reading anchors (session restore is on by
  default). Includes outline, back/forward history, keyboard reading keys,
  image/diagram lightbox (PNG/SVG copy and save), reading progress and time,
  native wheel glides that rebuild no reader view frames, selection stats,
  bookmarks, annotations with Markdown export, task inbox and backlinks across
  open documents, hover link peek for open local targets, and a structure
  minimap.
- Edits with a split source editor and live preview, switching to a virtualized
  block editor for large files: explicit save/Save As with line-ending and BOM
  preservation, crash-recovery drafts, file watching and conflict guards,
  multi-caret (`Ctrl+D`, `Ctrl+Alt+↑/↓`, Ctrl/Cmd+click), spellcheck with
  system Hunspell dictionaries or an imported `.dic`/`.aff` pair,
  format/Insert/Tools bars, slash commands, go-to-line and find/replace.
- Finds and replaces with a command palette, outline, folder search, reader
  find with literal/whole-word/regex options and a case toggle, folder-wide
  replace with mandatory preview, content search across open documents, and
  table filtering.
- Edits tables on a grid (2D selection, TSV paste/copy, undo journal), with
  row/column insert, delete, move and column alignment in the grid toolbar,
  plus table tools for sort, transpose, TSV paste and CSV export. Renames or
  moves documents with link rewriting (Markdown, wiki links, raw HTML
  `<a href>` and multi-line labels) across the browser root, source/destination
  and open-document folders after a confirmation listing affected links;
  includes text transforms (case, sort/dedupe, task toggle, renumber, extract
  selection), `[[wiki]]` autocomplete, named bookmarks, bounded save snapshots
  with restore, Markdown diagnostics, compare two tabs and git diff against
  HEAD, git-aware folder badges, named workspaces, reading queue, new-document
  templates and a custom shortcut editor.
- Has presentation mode (slides split on top-level `---`, else H1 headings) and
  focus/typewriter reading mode, and a full kit-palette theme editor with JSON
  import/export.
- Exports self-contained HTML, EPUB 3, DOCX and PDF, prints via a temporary PDF
  in the system viewer, and copies whole-document or selection rich text (with a
  plain Markdown fallback).
- Speaks six interface languages (English, Italian, German, French, Spanish,
  Chinese), exposes an accessible tree, and ships Auto plus light, sepia, dark
  and black themes.
- Checks once per UTC day at startup for a newer release and shows a popup with
  a link; it never downloads, installs or restarts anything.
- Works offline. No account, ads or telemetry; the only automatic network
  request is that read-only release check.

## Install

Download the latest release:

| Platform | Assets |
|---|---|
| Linux | `lmdv-0.18.2-x86_64.AppImage` or the raw `lmdv-0.18.2-x86_64` binary |
| Windows | `lmdv-0.18.2-installer.exe` or the raw `lmdv-0.18.2-windows-x86_64.exe` |
| macOS | `lmdv-0.18.2-macos-aarch64.tar.gz` (Apple silicon) or `lmdv-0.18.2-macos-x86_64.tar.gz` (Intel) |

```bash
chmod +x lmdv-0.18.2-x86_64.AppImage
./lmdv-0.18.2-x86_64.AppImage path/to/file.md
```

On macOS, unpack the tarball for your chip and run the binary (Apple silicon
shown; use the `x86_64` tarball on Intel):

```bash
tar -xzf lmdv-0.18.2-macos-aarch64.tar.gz
./lmdv path/to/file.md
```

If Gatekeeper blocks an unpacked binary, clear its quarantine with
`xattr -d com.apple.quarantine lmdv`. The Windows installer is per-user and
adds a Start Menu entry; the raw `.exe` needs no install.

Every release publishes `SHA256SUMS`, a detached `SHA256SUMS.asc` signature
and the public key. Verify a download with:

```bash
gpg --import lmdv-release-key.asc
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum -c SHA256SUMS --ignore-missing
```

## Build from source

Rune pins Rust **1.99.1**. On CachyOS/Arch:

```bash
sudo pacman -S --needed libxkbcommon libxkbcommon-x11 wayland mesa-vulkan-drivers
rustup toolchain install 1.99.1
rustup component add rustfmt clippy --toolchain 1.99.1
```

Inline video/audio playback on Linux also needs GStreamer 1.0 and codec plugins
installed at runtime (for example `gstreamer`, `gst-plugins-base` and
`gst-plugins-good` on Arch; the build does not require them).

```bash
cargo build --release -p lmdv
target/release/lmdv path/to/file.md
```

The CLI is `lmdv [--new-window] [--restore-session] [file[#section]] [--line N]`
(also `--no-restore-session`, `-l N`, `--line=N`, `--`). Only the first
positional path is used; `file.md#section` lands on a matching heading. A second
launch opens the file in the running instance.

## Make it your Markdown handler

`scripts/install-md-handler.sh` registers the current build as your per-user
handler. By default the launcher it installs picks whichever of
`target/debug/lmdv` or `target/release/lmdv` is newer at launch, so rebuilding
needs no reinstall; `--dev` and `--release` prefer one profile. It also installs
an empty "New → Markdown document" template in the XDG Templates folder unless
`--no-template` is passed.

```bash
./scripts/install-md-handler.sh --dev        # prefer target/debug
./scripts/install-md-handler.sh --release    # prefer target/release
./scripts/install-md-handler.sh              # newest of the two
./scripts/install-md-handler.sh --uninstall  # restore the previous handler
```

Useful flags: `--binary PATH`, `--repo PATH`, `--prefix DIR`, `--no-wrapper`,
`--no-mime`, `--no-template`, `--template-dir DIR`, `--allow-missing`,
`--purge`, `--force`, `--dry-run`, `--help`. If the handler does not appear,
run `update-desktop-database ~/.local/share/applications`, then
`gio open file.md`; on Plasma, log out/in or run `kbuildsycoca6`. See
[`docs/LINUX_INTEGRATION.md`](docs/LINUX_INTEGRATION.md) for the full test
plan.

## Limits

- **Platform runtime.** Linux is the primary, runtime-validated daily-use
  target. Windows core runtime basics (single instance, associations,
  open/reveal, save conflicts, DACL, Default Apps, install/uninstall) were
  manually confirmed, and the titlebar (palette caption ink and Windows 11
  corner rounding), inline media playback and the subtitle overlay were
  runtime-verified on Windows and macOS (2026-12-18). The 0.18 SVG,
  subtitle-placement and scroll changes, the 0.18.1 layer-clipping and Settings
  fixes, and the 0.18.2 table-width fit are covered by tests and headless
  captures. Both platforms remain compile-checked in CI; macOS has no automated
  runtime checklist, so platform checks stay manual there.
- **Wayland.** External file drags are not delivered to the app; tab tear-out,
  cross-window tab drag and always-on-top are X11-only (Wayland uses menu
  actions such as Move tab to window…). Dragging a single tab to move the
  window uses a menu substitute.
- **Client-side frame.** Linux rounded corners need a compositing manager on
  X11; bare X11 falls back to square corners with no rounded clip (the floating
  hairline border stays).
- **Math.** Formulas are rendered as images: they are not selectable or
  searchable as text, and exports embed 2× PNG formulas with TeX alt text (no
  MathML or Word OMML).
- **Media.** Local document-relative video/audio only; Linux needs GStreamer
  1.0 with codec plugins, and non-local or failed media show a placeholder with
  Open externally. Subtitle tracks are local WebVTT/SRT only (2 MiB/4,096-cue
  caps) with inline bold/italic/underline and WebVTT align/line/position/size
  placement overlaid on the frame; a selector switches between local tracks,
  and HTML/EPUB export embeds them. WebVTT cue classes/animations/vertical
  writing and SRT positioning are not rendered.
- **Inline SVG.** Vector shapes, transforms, dash patterns, linear/radial
  gradients, local `defs`/`use`/`symbol` sizing, sampled gradient strokes and
  safe SVG CSS (tag/class/id/compound selectors, inline styles and `<style>`)
  draw; external SVG references are refused. `clip-path`/masks, radial focal
  offsets (`fx`/`fy`), `spreadMethod` repeat/reflect, external/linked
  stylesheets, at-rules, descendant/pseudo/attribute selectors and `!important`
  remain unsupported or pad/clamp; `<symbol>` overflow is not clipped and
  gradient strokes fall back to the midpoint colour past their sampling budget.
  The lightbox copies or saves images and diagrams as PNG, and diagrams also as
  SVG; there is no SVG document export.
- **Markdown and HTML subset.** Raw HTML is tag-filtered and allowlisted;
  unsupported tags and attributes are dropped or reduced. `[[wiki]]`
  autocomplete needs the folder listing loaded.
- **Search.** Reader find is case-insensitive by default with a case toggle;
  regex matches stay within one inline block and zero-length matches are
  skipped. Find covers front matter, TOC labels, custom callout titles, math
  TeX, Mermaid source and raw HTML. Folder-wide replace scans up to 4,000 files,
  8 MiB per file, 64 MiB total and 20,000 matches, skipping dirty open files and
  files changed since the preview.
- **Tables, rename and move.** The grid edits top-level GFM tables (nested or
  mixed-prefix tables are refused) and supports row/column insert, delete and
  move plus column alignment; Table tools cover sort, transpose, TSV paste and
  CSV export. Rename/move rewrites relative Markdown links, wiki links and raw
  HTML `<a href>` spellings, including multi-line labels and titles, across the
  folder browser root (when the document is inside it), the source/destination
  folders and open-document folders; files elsewhere on disk are not scanned.
- **Exports.** DOCX uses 2× PNG math (no OMML); EPUB navigation labels are
  plain text per EPUB 3; PDF may split long code/tables across pages, and raw
  HTML support follows the parser subset.
- **Spellcheck.** No dictionary is bundled; the switch appears when a Hunspell
  `.aff`/`.dic` pair is found in the app's data folder,
  `$XDG_DATA_HOME/hunspell`, `/usr/share/hunspell` or `/usr/share/myspell`.
  Settings → Dictionary always offers importing a `.dic` file with its sibling
  `.aff`, which installs the pair into the app data folder and reloads
  spellcheck live.
- **Large documents.** Files over 8 MiB open in the reader and skip automatic
  edit entry (`Ctrl+E` still edits); the open cap is 32 MiB. Block mode is
  chosen when the edit session starts (Auto enables it above 64 KiB or 1500
  lines).
- **Scrolling.** Ordinary wheel notches and their glide rebuild no reader view
  frames: heading, footnote, table and anchor positions are derived on the
  frame clock from the stored unscrolled layout, and the progress hairline is a
  live value. With the outline open, its scroll-spy reveal still commits once
  per active-heading change (O-03); rare discrete section-line and post-idle
  reading-block refreshes also commit.
- **Memory.** Rune keeps a closed document's layout memory resident for up to
  about 10 seconds after the last frame (or immediately when the window is
  hidden), then releases it and trims the allocator. The active peak is
  unchanged.
- **Packaging.** The `SHA256SUMS` file and the Linux AppImage have detached GPG
  signatures (`.asc`); Windows binaries are Authenticode-signed when the
  optional signing secrets are configured.
- **Multi-caret.** Ctrl/Cmd+click adds carets in every text field; `Ctrl+D`
  and `Ctrl+Alt+↑/↓` are wired in the active editor field (the active block in
  block mode).

## Development

- Current state and known issues: [`docs/STATUS.md`](docs/STATUS.md)
- Notable changes: [`CHANGELOG.md`](CHANGELOG.md)
- Authoritative 342-row behavior spec: [`docs/BEHAVIOR_SPEC.md`](docs/BEHAVIOR_SPEC.md)
- Design and ownership: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- Fixtures, scenes and gates: [`docs/TESTING.md`](docs/TESTING.md)
- Decisions and risks: [`docs/DECISIONS.md`](docs/DECISIONS.md),
  [`docs/RISKS_AND_SPIKES.md`](docs/RISKS_AND_SPIKES.md)
- Agent/contributor rules: [`AGENTS.md`](AGENTS.md)

CI runs the full workspace gate on Linux (with an explicit qpdf/poppler PDF
validation step) for every push to `main` and every pull request, and
compile-checks the workspace on `windows-latest` and `macos-latest`. The macOS
job is compile-only: release tarballs are built on GitHub's macOS runners, and
macOS runtime is not tested. Releases are tag-driven through
[`.github/workflows/release.yml`](.github/workflows/release.yml).

## License and provenance

MIT. The vendored Rune workspace keeps its own MIT license in
[`vendor/rune/`](vendor/rune/). Inspired by Leggimi.
