# Vendored Rune

- Repository: https://github.com/anomalyco/rune
- Pinned rev: `6ddd99482b2b8de6685d345b96dbc9b3ed99d6be`
- Vendored: 2026-12-13T10:19:11Z
- Toolchain: 1.99.1
- Source: `/home/leandro/.cache/lmdv-rune-releasefix`

This tree is managed by `scripts/vendor-rune.sh`. Do not edit it by hand:
put changes in `vendor/rune/patches/*.patch` and apply them with
`scripts/apply-rune-patches.sh`. The root workspace repeats Rune's
`[patch.crates-io]` entries because a dependency's patches do not apply to
the dependent workspace.
