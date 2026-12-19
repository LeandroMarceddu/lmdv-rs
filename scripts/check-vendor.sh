#!/usr/bin/env bash
# Check that vendor/rune is the pinned tree, that the root workspace repeats
# Rune's patched crates, and that release headless runs keep Rune's tooling.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
DEST="$ROOT/vendor/rune"
REF="$ROOT/docs/RUNE_PIN.md"
rc=0

fail() { echo "FAIL: $*" >&2; rc=1; }

[ -f "$DEST/Cargo.toml" ] || fail "vendor/rune/Cargo.toml is missing"
[ -f "$DEST/crates/rune/Cargo.toml" ] || fail "vendor/rune/crates/rune is missing"

want="$(sed -n 's/^- Snapshot commit: `\([0-9a-f]*\)`.*/\1/p' "$REF" | head -1)"
have="$(sed -n 's/^- Pinned rev: `\([0-9a-f]*\)`.*/\1/p' "$DEST/UPSTREAM.md" 2>/dev/null | head -1)"
if [ -n "$want" ] && [ "$have" != "$want" ]; then
    fail "vendored rev '$have' != reference rev '$want'"
fi

# Rune retired its forked vendor tree (wgpu/winit/parley_engine etc.); the root
# workspace uses Rune's own crate dependencies directly.
if grep -q "vendor/rune/vendor/" "$ROOT/Cargo.toml"; then
    fail "root Cargo.toml still references Rune's retired vendor tree"
fi

# Upstream retired sctk-adwaita (#7558) and tiny-skia-path (#7559).
for retired in sctk-adwaita tiny-skia-path; do
    if grep -qE "^$retired[[:space:]]*=" "$ROOT/Cargo.toml"; then
        fail "root Cargo.toml still references retired crate $retired"
    fi
done

# Release builds only keep `--snap`, `--tree` and `--script` with `tooling`.
grep -q '"tooling"' "$ROOT/Cargo.toml" \
    || fail "root Cargo.toml does not enable Rune's tooling feature for release headless runs"

patches=0
if [ -d "$DEST/patches" ]; then
    patches="$(find "$DEST/patches" -maxdepth 1 -name '*.patch' -type f | wc -l)"
fi
if (( patches != 0 )); then
    fail "unexpected local Rune patches: $patches (retired upstream #6729/#6781)"
fi
echo "vendor: ${have:-unknown} (reference: ${want:-unknown}), local patches: 0 (retired upstream)"
if (( rc == 0 )); then echo "vendor check: OK"; else exit 1; fi
