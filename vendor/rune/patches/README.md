# Rune patches

Local patches against pin `015f500` (`docs/RUNE_PIN.md`), one file per patch,
generated with `diff -uN --label a/<rel> --label b/<rel>` from a pristine vendored
tree. Apply/check with `scripts/apply-rune-patches.sh`; patches are idempotent.

Upstream #5485 moved the kit's shell sources from `crates/rune-kit/src/shell/`
to `crates/rune-kit-core/src/shell/`; `rune-kit/src/lib.rs` is now
`pub use rune_kit_core::*`. Every patch below therefore carries the new
`crates/rune-kit-core/...` paths, and the public APIs stay re-exported by
`rune-kit`. The Saved slot moved into `tab_strip/tab/slot.rs` (0004).

| Patch | File | Why |
|---|---|---|
| 0001 | `crates/rune-kit-core/src/shell/toolbar.rs` | `Toolbar::center` flexes between the leading and trailing slots instead of pinning a fixed overlay; adds `Toolbar::label` so a custom centre keeps the band's accessible name. A spacer is kept when there is no centre. |
| 0002 | `crates/rune-kit-core/src/shell/tab_strip.rs` | Adds `TabItemStatus::Saved`, `TabWords::saved`, `TabStrip::intrinsic_width` and the 5 pt drag-slop doc. |
| 0003 | `crates/rune-kit-core/src/shell/tab_strip/layout.rs` | For `ShrinkThenScroll`, measures each tab's title with the upstream `tab::intrinsic_width` helper and clamps with `clamp_tab_width`, then shrinks widths together to the policy's floor before scrolling. No duplicated measurement or nested chrome constant. |
| 0004 | `crates/rune-kit-core/src/shell/tab_strip/tab/slot.rs` | Draws the Saved check in the close slot (`tab-saved-{id}`) and names it for assistive technology. |
| 0005 | `crates/rune-kit-core/src/shell/tab_strip/drag.rs` | Tab reorder slop 4 pt → 5 pt. |
| 0006 | `crates/rune-kit-core/src/shell/reorder.rs` | Sidebar/list reorder slop 4 pt → 5 pt. |

No tests are added to Rune: the patch proof test file was removed. lmdv's own tests cover the patched behavior.

Regenerate from a pristine `015f500` tree (no `.git`) with the commands in
`scripts/apply-rune-patches.sh`'s header; verify each with `patch -p1 --dry-run`
against that tree and then `scripts/apply-rune-patches.sh --check` against
`vendor/rune`. The pinned upstream tree is not rustfmt-clean with the local
1.99.1 toolchain, so do not run crate-wide `cargo fmt` here: it reformats
unrelated upstream files and bloats these patches.

Upstream requests: anomalyco/rune#6727 (Toolbar centre/label) and
#6728 (Saved status, ShrinkThenScroll widths, slop). Adjacent but not
equivalent: #3694 (WindowTitlebar only) and #3751 (TabOverflow::Scroll only).
