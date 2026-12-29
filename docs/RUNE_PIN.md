# Rune pin

- Repository: https://github.com/anomalyco/rune
- Snapshot commit: `efca0b55e6cfc5648b3b2636cff1b684ee6ebbcd`
- Branch: `dev`
- Snapshot date: 2026-12-19
- The pin is the merge commit of #10071 (`El::modal_exempt` and
  `SplitView`/`Page`/`Toolbar` `window_drag`), which also carries #10044
  (`WheelForward` and `Tx::forward_wheel_with`). Upstream head at the time was
  `17be09df`.
- Since `f968704` Rune split its runtime into the `rune-el`, `rune-runtime`,
  `rune-runtime-a11y`, `rune-runtime-paint`, `rune-render-core`,
  `rune-render-fx`, `rune-host`, `rune-shell`, `rune-layout`, `rune-shape` and
  related crates, and retired the forked `vendor/` tree (`wgpu`, `wgpu-hal`,
  `naga`, `winit`, `parley_engine` now come from Rune's normal crate
  dependencies). The root workspace therefore has no `[patch.crates-io]`.
- License: MIT
- Toolchain pinned by upstream: Rust `1.99.1` (`rust-toolchain.toml`)

The full Rune workspace is vendored in [`vendor/rune/`](../vendor/rune/). This
file is the pin the vendor scripts read; `vendor/rune/UPSTREAM.md` records what
was actually vendored. Do not re-point the pin without re-vendoring, adapting
app call sites to renamed upstream APIs and rerunning the goldens. There are no
local patches to re-apply.

The root workspace consumes Rune with `default-features = false`, so its
`layer-effects` feature must stay in the explicit feature list. At `efca0b55`
Rune drops `Kind::Layer` clips and fades when that feature is off (upstream
later added a flattening fallback); without it scrolled article content paints
over the header and layer image instances ghost through menus, sidebars and
dialogs. The `lmdv` crate's `rune_layer_effects_feature_is_enabled` unit test
guards the feature entry.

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
