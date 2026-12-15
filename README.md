# lmdv

A native, cross-platform Markdown viewer and editor written in Rust with
[Rune](https://github.com/anomalyco/rune). GPU-rendered, with no webview.

<img src="site/assets/reader-sepia.png" alt="lmdv reading a Markdown document in the sepia theme" width="860">

**Latest release: v0.16.0** ·
[Download](https://github.com/LeandroMarceddu/lmdv-rs/releases/latest) ·
[Website](https://leandromarceddu.github.io/lmdv-rs/)

Linux is the validated daily-use target: Wayland and X11, with lmdv's own
titlebar and rounded window frame. Windows and macOS draw the same titlebar (Rune's
caption buttons on Windows, native traffic lights on macOS); Windows ships an
installer and macOS builds for both Apple silicon and Intel, but runtime
verification on either is still manual, so neither is claimed as fully supported
yet.

## What it does

- Opens `.md` files by double-click, drag-and-drop, command line, or the
  folder browser.
- Reads GitHub-flavored Markdown: tables, task lists, footnotes, callouts,
  front matter, syntax-highlighted code, Mermaid diagrams, math, images and
  video/audio playback (inline on Linux).
- Remembers reading positions, recent files, themes and text settings.
- Edits with a source editor and live preview: explicit save, crash-recovery
  drafts, file watching and conflict guards.
- Finds and replaces, with a command palette, outline, folder search, reader
  regex/whole-word find, folder-wide replace with preview, and filtering.
- Edits tables on a grid, renames or moves documents with link rewriting after
  a confirmation, keeps named bookmarks, text transforms, `[[wiki]]`
  autocomplete, local backlinks, link peek, save snapshots, task inbox,
  structure minimap, diagnostics, presentation mode, focus mode and a full
  kit-palette theme editor.
- Exports self-contained HTML, EPUB, DOCX and PDF, prints, and copies rich
  text.
- Speaks six interface languages, exposes an accessible tree, and ships four
  themes: light, sepia, dark and black.
- Checks once a day for a newer release and shows a popup with a link; it never
  downloads, installs or restarts anything.
- Works offline. No account, ads or telemetry; the only automatic network
  request is that one read-only release check.

## Install

Download the latest release:

| Platform | Assets |
|---|---|
| Linux | `lmdv-0.16.0-x86_64.AppImage` or the raw `lmdv-0.16.0-x86_64` binary |
| Windows | `lmdv-0.16.0-installer.exe` or the raw `lmdv-0.16.0-windows-x86_64.exe` |
| macOS | `lmdv-0.16.0-macos-aarch64.tar.gz` (Apple silicon) or `lmdv-0.16.0-macos-x86_64.tar.gz` (Intel) |

```bash
chmod +x lmdv-0.16.0-x86_64.AppImage
./lmdv-0.16.0-x86_64.AppImage path/to/file.md
```

On macOS, unpack the tarball for your chip and run the binary (Apple silicon
shown; use the `x86_64` tarball on Intel):

```bash
tar -xzf lmdv-0.16.0-macos-aarch64.tar.gz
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

```bash
cargo build --release -p lmdv
target/release/lmdv path/to/file.md
```

The CLI is `lmdv [--new-window] [file] [--line N]` (also `-l N`, `--line=N`,
`--`). A second launch opens the file in the running instance.

## Make it your Markdown handler

`scripts/install-md-handler.sh` registers the current build as your per-user
handler. It installs a stable launcher that follows whichever of
`target/debug/lmdv` or `target/release/lmdv` is newer, so rebuilding needs no
reinstall.

```bash
./scripts/install-md-handler.sh --dev        # prefer target/debug
./scripts/install-md-handler.sh --release    # prefer target/release
./scripts/install-md-handler.sh              # newest of the two
./scripts/install-md-handler.sh --uninstall  # restore the previous handler
```

Useful flags: `--binary PATH`, `--no-wrapper`, `--no-mime`, `--dry-run`,
`--purge`, `--force`, `--help`. If the handler does not appear, run
`update-desktop-database ~/.local/share/applications`, then
`gio open file.md`; on Plasma, log out/in or run `kbuildsycoca6`. See
[`docs/LINUX_INTEGRATION.md`](docs/LINUX_INTEGRATION.md) for the full test
plan.

## Limits

- macOS tarballs for Apple silicon and Intel are published beside the Linux and
  Windows assets; macOS has no manual runtime checklist yet.
- Windows runtime checks (single instance, default handler, open/reveal,
  install/uninstall) are still manual; the build is compile-checked and
  installer-built, not yet claimed as fully verified.
- Multi-cursor is not implemented; `Ctrl+D` selects the next occurrence.
- Inline SVG draws vector shapes; advanced SVG features (`defs`/`use`,
  gradients, CSS, `clip-path`, dasharray) still fall back to their source.
- Wheel-tick frames on large documents rebuild the view (~27–47 ms p95);
  incremental glide frames meet the 8 ms budget (OI-201).
- Linux's rounded window corners need a compositing manager on X11; on a bare
  X11 session without one the corners fall back to the window clear.
- Rune keeps a closed document's layout memory resident for up to about
  10 seconds after the last frame (or immediately when the window is hidden),
  then releases it and trims the allocator. The active peak is unchanged.

## Development

- Current state and known issues: [`docs/STATUS.md`](docs/STATUS.md)
- Notable changes: [`CHANGELOG.md`](CHANGELOG.md)
- Authoritative 342-row behavior spec: [`docs/BEHAVIOR_SPEC.md`](docs/BEHAVIOR_SPEC.md)
- Design and ownership: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- Fixtures, scenes and gates: [`docs/TESTING.md`](docs/TESTING.md)
- Decisions and risks: [`docs/DECISIONS.md`](docs/DECISIONS.md),
  [`docs/RISKS_AND_SPIKES.md`](docs/RISKS_AND_SPIKES.md)
- Agent/contributor rules: [`AGENTS.md`](AGENTS.md)

CI runs the full workspace gate on Linux for every push to `main` and every
pull request; Windows is compile-checked on `windows-latest`. macOS is
compile-checked locally with Zig `cc` for both architectures (see
`docs/TESTING.md`); there is no macOS CI runner yet. Releases are
tag-driven through
[`.github/workflows/release.yml`](.github/workflows/release.yml).

## License and provenance

MIT. The vendored Rune workspace keeps its own MIT license in
[`vendor/rune/`](vendor/rune/). Inspired by Leggimi.
