# Vendored Rune

- Repository: https://github.com/anomalyco/rune
- Pinned rev: `39a8c3fb17ff491ed04912b5b01a3ee3b0c6f329`
- Vendored: 2026-11-28T16:27:43Z
- Toolchain: 1.99.1
- Source: `/tmp/opencode/rune-delta-port`

This tree is managed by `scripts/vendor-rune.sh`. Do not edit it by hand:
put changes in `vendor/rune/patches/*.patch` and apply them with
`scripts/apply-rune-patches.sh`. The root workspace repeats Rune's
`[patch.crates-io]` entries because a dependency's patches do not apply to
the dependent workspace.
