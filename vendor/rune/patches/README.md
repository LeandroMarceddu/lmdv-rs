# Rune patches

Local patches against pin `f22ab04` (`docs/RUNE_PIN.md`), one file per patch,
generated with `diff -uN --label a/<rel> --label b/<rel>` from a pristine vendored
tree. Apply/check with `scripts/apply-rune-patches.sh`; patches are idempotent.

| Patch | File | Why |
|---|---|---|
| 0001 | `crates/rune-kit/src/shell/toolbar.rs` | `Toolbar::center` flexes between the leading and trailing slots instead of pinning a fixed overlay; adds `Toolbar::label` so a custom centre keeps the band's accessible name. |
| 0002 | `crates/rune-kit/src/shell/tab_strip.rs` | Adds `TabItemStatus::Saved`, `TabWords::saved`, `TabStrip::intrinsic_width` and the 5 pt drag-slop doc. |
| 0003 | `crates/rune-kit/src/shell/tab_strip/layout.rs` | Measures each tab's title and shrinks the widths together to the overflow policy's floor before scrolling. |
| 0004 | `crates/rune-kit/src/shell/tab_strip/tab.rs` | Draws the Saved check in the close slot (`tab-saved-{id}`) and names it for assistive technology. |
| 0005 | `crates/rune-kit/src/shell/tab_strip/drag.rs` | Tab reorder slop 4 pt → 5 pt. |
| 0006 | `crates/rune-kit/src/shell/reorder.rs`, `crates/rune-kit/src/shell/reorder_tests.rs` | Sidebar/list reorder slop 4 pt → 5 pt and its regression test. |
| 0007 | `crates/rune-kit/src/shell/tab_strip/tests.rs` | Regression tests for 5 pt slop, measured widths and the Saved check. |

Regenerate from `/tmp/opencode/rune-pristine-f22ab04` after changing any patched
file; verify each with `patch -p1 --dry-run` against that tree and then
`scripts/apply-rune-patches.sh --check` against `vendor/rune`.
