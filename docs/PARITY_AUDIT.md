# Parity audit

Status of every behavior in [`BEHAVIOR_SPEC.md`](BEHAVIOR_SPEC.md), checked against the
checkout (initial audit 2026-11-20; rows updated through 2026-12-17). The detailed tables and evidence live in [`audit/`](audit/):

- [`audit/reading-outline-preview.md`](audit/reading-outline-preview.md) — R, O, V (63 rows)
- [`audit/tabs-windows-browser-palette.md`](audit/tabs-windows-browser-palette.md) — T, W, D, F, C (88)
- [`audit/editor-markdown-links.md`](audit/editor-markdown-links.md) — E, M, L (89)
- [`audit/export-system-a11y-i18n-help-persistence.md`](audit/export-system-a11y-i18n-help-persistence.md) — X, S, A, I, H, P (102)

**Statuses:** `done` meets the acceptance criterion with a named test/scene/fixture;
`substitute` is an accepted different mechanism (linked from `FEATURE_PARITY` or an OI);
`partial` is implemented with a named clause missing; `missing` has no implementation;
`n/a` is platform-specific and not applicable on Linux.

`PARITY_CHECKLIST.md` is generated from these tables, so the checkbox list always
matches this audit.

## Totals

**342 rows:** 282 done, 42 substitute, 0 partial, 0 missing, 18 n/a.

| Area | Rows | Done | Substitute | Partial | Missing | n/a |
|---|---:|---:|---:|---:|---:|---:|
| Reading and viewer | 30 | 27 | 3 | 0 | 0 | 0 |
| Tabs and windows | 35 | 31 | 4 | 0 | 0 | 0 |
| Editor | 40 | 37 | 2 | 0 | 0 | 1 |
| Markdown rendering | 34 | 33 | 1 | 0 | 0 | 0 |
| Full-window preview | 18 | 18 | 0 | 0 | 0 | 0 |
| Share, print and export | 16 | 14 | 2 | 0 | 0 | 0 |
| File browser and folder search | 22 | 20 | 2 | 0 | 0 | 0 |
| Outline, section line and history | 15 | 14 | 1 | 0 | 0 | 0 |
| Command palette | 13 | 12 | 1 | 0 | 0 | 0 |
| Links and media | 15 | 14 | 0 | 0 | 0 | 1 |
| System, CLI and file integration | 27 | 14 | 6 | 0 | 0 | 7 |
| Window chrome | 10 | 6 | 0 | 0 | 0 | 4 |
| Drag and drop | 8 | 7 | 1 | 0 | 0 | 0 |
| Help, start page, notices, rating | 13 | 12 | 0 | 0 | 0 | 1 |
| Accessibility | 15 | 14 | 1 | 0 | 0 | 0 |
| Internationalization | 11 | 8 | 2 | 0 | 0 | 1 |
| Persistence | 20 | 1 | 16 | 0 | 0 | 3 |
| **All** | **342** | **282** | **42** | **0** | **0** | **18** |

## P0 gaps (0)

Priority-0 rows that are not yet done. The full evidence and the precise missing
clause are in the area files.

## How this is maintained

1. Re-run the audit for the affected areas after a batch (read the spec rows, the
   implementation and the tests; do not mark `done` without evidence).
2. Update the area table; run `scripts/gen-parity-audit.py` and
   `scripts/gen-parity-checklist.py`. `--check` enforces the checklist in the gate.
3. Add a row to `OPEN_ITEMS.md` for a gap that needs a decision or a substitute
   acceptance; the audit keeps the per-behavior status.
