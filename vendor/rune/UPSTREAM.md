# Vendored Rune

- Repository: https://github.com/anomalyco/rune
- Pinned rev: `ca93d0620cf49be11f15b929434df92d7a34903e`
- Vendored: 2026-12-13T09:27:27Z
- Toolchain: 1.99.1
- Source: `/home/leandro/.cache/lmdv-rune-bump/upstream`

This tree is managed by `scripts/vendor-rune.sh`. Do not edit it by hand:
put changes in `vendor/rune/patches/*.patch` and apply them with
`scripts/apply-rune-patches.sh`. The root workspace repeats Rune's
`[patch.crates-io]` entries because a dependency's patches do not apply to
the dependent workspace.
