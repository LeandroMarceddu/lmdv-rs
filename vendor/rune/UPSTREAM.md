# Vendored Rune

- Repository: https://github.com/anomalyco/rune
- Pinned rev: `015f50049ba6a7fcfcb4fc5c68cd21e541b8ed51`
- Vendored: 2026-12-12T13:43:23Z
- Toolchain: 1.99.1
- Source: `/home/leandro/.cache/lmdv-rune/upstream`

This tree is managed by `scripts/vendor-rune.sh`. Do not edit it by hand:
put changes in `vendor/rune/patches/*.patch` and apply them with
`scripts/apply-rune-patches.sh`. The root workspace repeats Rune's
`[patch.crates-io]` entries because a dependency's patches do not apply to
the dependent workspace.
