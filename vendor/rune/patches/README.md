# Rune patches

There are **no local Rune patches**. The last six rune-kit patches were
retired at Rune `ca93d0620cf49be11f15b929434df92d7a34903e` (2026-12-13):
upstream implemented every behavior they carried.

- **#6729** (merged PR, closes #6727): flexible `Toolbar::center` — the centre
  is a real flex child, so a custom centre title stays geometrically centred at
  every width and truncates instead of running under a side control — plus
  `Toolbar::label`, which keeps the accessible name on the toolbar landmark.
- **#6781** (merged PR, closes #6728): `TabItemStatus::Saved`, the Saved check
  drawn in the close slot as `tab-saved-{id}`, `ShrinkThenScroll` intrinsic
  widths (`TabStrip::intrinsic_widths(bool)`), and configurable slop
  (`TabStrip::drag_threshold(f32)`, `Reorder::drag_threshold(f32)`) so 5 pt is
  an app setting rather than a patched constant.

The four original core patches were retired earlier: close veto by upstream
`CloseResponse` at `f4ec14e`, and inline objects/a11y/highlight/Mermaid SVG by
Rune `07bf8c5d3` (#2743). See `docs/RUNE_DELTA_2026-11-28.md`.

`scripts/apply-rune-patches.sh` is a safe no-op and
`scripts/apply-rune-patches.sh --check` is clean. `scripts/check-vendor.sh`
still verifies the pin and the vendored `[patch.crates-io]` crates.

Do not add a patch here without a `docs/DECISIONS.md` record and a parity ID;
report Rune bugs upstream as issues instead.
