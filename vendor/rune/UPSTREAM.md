# Vendored Rune

- Repository: https://github.com/anomalyco/rune
- Pinned rev: `f22ab04cad8ea08f2fd7641c376a8e48e7aa1989`
- Vendored: 2026-12-08T19:12:40Z
- Toolchain: 1.99.1
- Source: `/tmp/opencode/rune-upstream-check`

This tree is managed by `scripts/vendor-rune.sh`. Do not edit it by hand:
put changes in `vendor/rune/patches/*.patch` and apply them with
`scripts/apply-rune-patches.sh`. The root workspace repeats Rune's
`[patch.crates-io]` entries because a dependency's patches do not apply to
the dependent workspace.
