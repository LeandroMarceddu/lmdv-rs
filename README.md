# lmdv

A native, cross-platform Markdown viewer and editor written in Rust with
[Rune](https://github.com/anomalyco/rune). GPU-rendered, with no webview.

<img src="site/assets/reader-sepia.png" alt="lmdv reading a Markdown document in the sepia theme" width="860">

**Latest release: v0.17.0** ·
[Download](https://github.com/LeandroMarceddu/lmdv-rs/releases/latest) ·
[Website](https://leandromarceddu.github.io/lmdv-rs/)

Linux is the validated daily-use target: Wayland and X11, with lmdv's own
32 pt titlebar and rounded window frame (`RUNE_LINUX_FRAME=0` keeps the native
frame). Windows and macOS draw a 32 pt title row too: Rune's caption buttons and
Aero Snap on Windows, native traffic lights and a centred document title on
macOS. Windows ships an installer and its core runtime checklist was manually
confirmed. The 0.16 titlebar (palette caption ink and Windows 11 corner
rounding), inline media playback and the subtitle overlay were runtime-verified
on Windows and macOS; CI compile-checks both platforms.

## What it does

- Opens `.md` files by double-click (Linux and Windows handler), file
  drag-and-drop (X11 and Windows; Wayland does not deliver external file drags),
  command line or the folder browser, with single-instance routing, multi-select
  open, session restore and crash recovery.
- Reads GitHub-flavored Markdown with tables, live task lists (ticks write with
  Undo), footnotes, GitHub callouts, flat YAML front matter, `[TOC]`,
  syntax-highlighted code with copy, local images and GitHub dark/light
  `<picture>` images, an allowlisted raw HTML subset (including
  `<figure>`/`<figcaption>`), inline SVG (shapes, dash patterns, gradients and
  local `defs`/`use`), 17 Mermaid diagram families (unsupported types keep
  their source with an error), GitHub-rules math, and local video/audio
  playback with local WebVTT/SRT `<track>` subtitles on Linux, Windows and
  macOS.
- Remembers per-file reading positions, recent files, themes and text settings,
  and restores windows, tabs and reading anchors (session restore is on by
  default). Includes outline, back/forward history, keyboard reading keys,
  image/diagram lightbox (PNG/SVG copy and save), reading progress and time,
  selection stats, bookmarks,
  annotations with Markdown export, task inbox and backlinks across open
  documents, hover link peek for open local targets, and a structure minimap.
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
  `<a href>` and multi-line labels) after a confirmation listing affected
  links;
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
| Linux | `lmdv-0.17.0-x86_64.AppImage` or the raw `lmdv-0.17.0-x86_64` binary |
| Windows | `lmdv-0.17.0-installer.exe` or the raw `lmdv-0.17.0-windows-x86_64.exe` |
| macOS | `lmdv-0.17.0-macos-aarch64.tar.gz` (Apple silicon) or `lmdv-0.17.0-macos-x86_64.tar.gz` (Intel) |

```bash
chmod +x lmdv-0.17.0-x86_64.AppImage
./lmdv-0.17.0-x86_64.AppImage path/to/file.md
```

On macOS, unpack the tarball for your chip and run the binary (Apple silicon
shown; use the `x86_64` tarball on Intel):

```bash
tar -xzf lmdv-0.17.0-macos-aarch64.tar.gz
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
  manually confirmed, and the 0.16 titlebar (palette caption ink and Windows 11
  corner rounding), inline media playback and the subtitle overlay were
  runtime-verified on Windows and macOS (2026-12-18). Both platforms remain
  compile-checked in CI; macOS has no automated runtime checklist, so platform
  checks stay manual there.
- **Wayland.** External file drags are not delivered to the app; tab tear-out,
  cross-window tab drag and always-on-top are X11-only (Wayland uses menu
  actions such as Move tab to window…). Dragging a single tab to move the
  window uses a menu substitute.
- **Client-side frame.** The Linux app-drawn caption buttons rely on Rune's
  internal `rune-frame`/`rune-caption` keys for modal isolation, and drag-region
  suppression is an app-side workaround; both are pinned by tests at Rune
  `f968704` (OI-251, OI-254). Linux rounded corners need a compositing manager
  on X11; bare X11 falls back to square corners with no rounded clip (the
  floating hairline border stays).
- **Math.** Formulas are rendered as images: they are not selectable or
  searchable as text, and exports embed 2× PNG formulas with TeX alt text (no
  MathML or Word OMML).
- **Media.** Inline playback handles local document-relative video/audio on
  Linux, Windows and macOS. Linux needs GStreamer 1.0 with codec plugins;
  Windows (Media Foundation/WASAPI) and macOS (AVFoundation) playback and the
  subtitle overlay were runtime-verified (2026-12-18). Local `<track>` WebVTT/SRT subtitles load
  off the UI thread (a `default` subtitle/caption track, else the first, with
  2 MiB/4,096-cue caps) and draw below the video frame; cue styling and
  positioning are not rendered, one track is shown at a time, and HTML/EPUB
  export keeps media without subtitle tracks. Poster images show as a note, and
  non-local or failed media show a placeholder with Open externally.
- **Inline SVG.** Vector shapes (rect/circle/ellipse/line/polyline/polygon/
  path/groups, transforms, solid fills/strokes and safe links), dash patterns,
  linear and radial gradients, and local `defs`/`use` draw; CSS stylesheets,
  `clip-path` and external SVG references are not supported. Radial focal
  offsets and spread modes, gradient strokes, `<use>` sizing and rotated
  object-bounding-box gradients are approximated. The lightbox copies
  or saves images and diagrams as PNG, and diagrams also as SVG; there is no SVG
  document export.
- **Markdown and HTML subset.** Raw HTML is tag-filtered and allowlisted;
  unsupported tags and attributes are dropped or reduced, and `<sub>`/`<sup>`
  reduce font size without shifting the baseline. `[[wiki]]` autocomplete
  needs the folder listing loaded.
- **Search.** Reader find is case-insensitive by default with a case toggle;
  regex matches stay within one inline block and zero-length matches are
  skipped (accent folding is not performed). Find covers front matter, TOC
  labels, custom callout titles, math TeX, Mermaid source and raw HTML.
  Folder-wide replace scans up to 4,000 files, 8 MiB per file, 64 MiB total and
  20,000 matches, skipping dirty open files and files changed since the preview.
- **Tables, rename and move.** The grid edits top-level GFM tables (nested or
  mixed-prefix tables are refused) and supports row/column insert, delete and
  move plus column alignment; Table tools cover sort, transpose, TSV paste and
  CSV export. Rename/move rewrites relative Markdown links, wiki links and raw
  HTML `<a href>` spellings, including multi-line labels and titles, and scans
  the original folder only.
- **Exports.** DOCX uses 2× PNG math (no OMML); EPUB navigation labels are
  plain text per EPUB 3; PDF may split long code/tables across pages, and raw
  HTML support follows the parser subset. CI validates the two generated PDF
  evidence exports with qpdf, pdfinfo and pdftotext.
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
- **Scrolling performance.** Wheel-tick frames on large documents rebuild the
  view (~27–47 ms p95); incremental glide frames meet the 8 ms budget (OI-201).
- **Memory.** Rune keeps a closed document's layout memory resident for up to
  about 10 seconds after the last frame (or immediately when the window is
  hidden), then releases it and trims the allocator. The active peak is
  unchanged.
- **Packaging.** The `SHA256SUMS` file and the Linux AppImage have detached GPG
  signatures (`.asc`); Windows binaries are Authenticode-signed when the
  optional signing secrets are configured.
- **Multi-caret scope.** Carets are added with `Ctrl+D`, `Ctrl+Alt+↑/↓` and
  Ctrl/Cmd+click in the active field (the active block in block mode); fields
  outside the editor stay single-caret.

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
