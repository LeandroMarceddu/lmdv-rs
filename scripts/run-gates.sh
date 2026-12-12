#!/usr/bin/env bash
# The workspace gate. Run from the repository root.
#
# This is the gate the orchestrator runs; a worker's "it passes" is not
# evidence. It intentionally does not build vendor/rune as a workspace member.
#
# Vendor patches are verified by apply-rune-patches.sh --check and the
# targeted rune-kit-core tests; the old separate patch-proof script built a
# second huge vendor target and was removed after it OOM'd.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"

echo "== parity checklist =="
python3 scripts/gen-parity-checklist.py --check

echo "== vendor =="
scripts/check-vendor.sh

echo "== fmt =="
scripts/fmt-check.sh

echo "== check =="
cargo check --workspace

echo "== test =="
cargo test --workspace

echo "== clippy =="
cargo clippy --workspace --all-targets

echo "== gate: OK =="
