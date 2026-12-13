# Rune pin

- Repository: https://github.com/anomalyco/rune
- Snapshot commit: `ca93d0620cf49be11f15b929434df92d7a34903e`
- Branch: `dev`
- Snapshot date: 2026-12-13
- Upstream head checked 2026-12-13: `ca93d0620cf49be11f15b929434df92d7a34903e`
  (same as the pin; includes the merged kit changes #6729 — flexible
  `Toolbar::center` + `Toolbar::label` — and #6781 — `TabItemStatus::Saved`,
  `ShrinkThenScroll` intrinsic widths and configurable drag slop)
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
