# Rune pin

- Repository: https://github.com/anomalyco/rune
- Snapshot commit: `f968704c7b090a72d2f222aec126313176602ca1`
- Branch: `dev`
- Snapshot date: 2026-12-15
- The pin is the merge commit of #7579 (reusable `EditableGrid`,
  `GridEditState`, 2D TSV codec, `TextInput::on_key_preview`, always-on 1-based
  table ARIA coordinates). Upstream head at the time was `1cea1088`.
- Since `6ddd9948` the tree also carries #7558 (retired vendored
  `sctk-adwaita` for Rune's GPU Wayland CSD frame; `wayland-csd-frame` /
  `wayland-csd-title` stay as no-op compatibility features) and #7559 (retired
  `tiny-skia-path`). The root workspace therefore patches only `wgpu`,
  `wgpu-hal`, `naga`, `winit` and `parley_engine`.
- License: MIT
- Toolchain pinned by upstream: Rust `1.99.1` (`rust-toolchain.toml`)

The full Rune workspace is vendored in [`vendor/rune/`](../vendor/rune/). This
file is the pin the vendor scripts read; `vendor/rune/UPSTREAM.md` records what
was actually vendored. Do not re-point the pin without re-vendoring, adapting
app call sites to renamed upstream APIs and rerunning the goldens. There are no
local patches to re-apply.

## Pin policy

- Pin the **rev**, not a branch. Upstream promises `dev` is never rewritten, but a rev makes builds reproducible.
- Rune is pre-release and does not accept pull requests. There are no local patches; report bugs upstream as issues.
- When bumping the rev, re-read the changelog, adapt app call sites to upstream API renames, run the golden snapshots, and update this file plus the vendored tree.
- Record any further divergence in `docs/DECISIONS.md`.

## Linux build dependencies (CachyOS/Arch)

```bash
sudo pacman -S --needed libxkbcommon libxkbcommon-x11 wayland mesa-vulkan-drivers
rustup toolchain install 1.99.1
```

The app itself is tested on Wayland and X11. Headless `--snap` runs do not need a display or `libxkbcommon-x11`.
